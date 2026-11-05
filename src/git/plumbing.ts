import path from "node:path";
import { StringDecoder } from "node:string_decoder";
import { isRuntimeString } from "../domain/runtime-type.js";

import { fs } from "../platform/hostFs.js";
import { requireGitBackend, runGitRaw, runGitRawAsync, runGitStreamAsync } from "../platform/proc.js";
import { bootstrapConfigEntry, localConfigValue } from "./configCache.js";
import { parseCaseCollisions, type CaseCollision, type CaseVariant } from "./caseCollision.js";
import { mainGitDir, readHeadDirect, resolveRefViaFs } from "./head.js";
import { createGitIgnoreMatcher, type GitIgnoreMatcher } from "./ignore.js";
import { readIndexPathBlobs } from "./indexRead.js";
import { buildTree } from "../merge/mergeCommits.js";
import { writeFullIndexViaFs } from "./indexWrite.js";
import { readLoose, writeLoose } from "./objectdb.js";
import { hashBlob } from "./objects.js";

/**
 * Thin wrapper around `git` plumbing. We avoid simple-git for these hot calls
 * because (a) plumbing commands are dirt-simple, (b) we sometimes pipe binary
 * to stdin (hash-object), and (c) we sometimes need a custom GIT_INDEX_FILE.
 *
 * Each call here is one short-lived `git` subprocess. The D8 lazy reconcile
 * path avoids this by reading .git/HEAD via fs (see git/head.ts). All other
 * commands accept one or two git spawns per invocation as the budget.
 *
 * Every call routes through the proc facet (runGitRaw) so MemoryPal can serve
 * the same argv from an in-memory backend without spawning git. The default
 * backend is null, so production stays a real subprocess, byte for byte.
 */

export interface GitResult {
  status: number;
  stdout: string;
  stderr: string;
}

export interface GitRunOptions {
  cwd: string;
  stdin?: string | Buffer;
  env?: NodeJS.ProcessEnv;
}

export function git(args: string[], opts: GitRunOptions): GitResult {
  // When encoding is "buffer", Node tries Buffer.from(input, encoding) on
  // string input, which throws "Unknown encoding: buffer". Convert strings
  // to a Buffer ourselves so callers can pass either.
  const stdin =
    isRuntimeString(opts.stdin) ? Buffer.from(opts.stdin, "utf8") : opts.stdin;
  const r = runGitRaw(args, { cwd: opts.cwd, stdin, env: opts.env });
  return {
    status: r.status,
    stdout: r.stdout.toString("utf8"),
    stderr: r.stderr,
  };
}

const lsTreeRecursiveZCache = new Map<string, string>();

export function lsTreeRecursiveZCached(ref: string, cwd: string): GitResult {
  const key = `${cwd}\0${ref}`;
  const cached = lsTreeRecursiveZCache.get(key);
  if (cached !== undefined) {
    return { status: 0, stdout: cached, stderr: "" };
  }
  const viaFs = lsTreeRecursiveZViaLoose(ref, cwd);
  if (viaFs) {
    if (viaFs.status === 0) {
      lsTreeRecursiveZCache.set(key, viaFs.stdout);
    }
    return viaFs;
  }
  const result = git(["ls-tree", "-r", "-z", ref], { cwd });
  if (result.status === 0) {
    lsTreeRecursiveZCache.set(key, result.stdout);
  }
  return result;
}

/**
 * `git ls-tree -r -z <commit>` from loose objects. ref must already be a full
 * commit oid (callers resolve HEAD first). null when packed/missing.
 */
function lsTreeRecursiveZViaLoose(ref: string, cwd: string): GitResult | null {
  if (!CONCRETE_OBJECT_ID.test(ref)) {
    const resolved = revParse(ref, cwd);
    if (!resolved || !CONCRETE_OBJECT_ID.test(resolved)) {
      return null;
    }
    ref = resolved;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return null;
  }
  let gitDir: string;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return null;
  }
  const lines: string[] = [];
  if (!appendLsTreeRecursive(gitDir, ref.toLowerCase(), "", lines)) {
    return null;
  }
  return { status: 0, stdout: lines.length > 0 ? `${lines.join("\0")}\0` : "", stderr: "" };
}

function appendLsTreeRecursive(gitDir: string, commitOrTree: string, prefix: string, lines: string[]): boolean {
  let treeOid = commitOrTree;
  if (prefix === "") {
    const commit = readLoose(gitDir, commitOrTree);
    if (!commit) {
      return false;
    }
    if (commit.type === "commit") {
      const treeMatch = commit.body.toString("utf8").match(/^tree ([0-9a-f]{40,64})/m);
      if (!treeMatch) {
        return false;
      }
      treeOid = treeMatch[1];
    } else if (commit.type !== "tree") {
      return false;
    } else {
      treeOid = commitOrTree;
    }
  }
  const tree = readLoose(gitDir, treeOid.toLowerCase());
  if (!tree || tree.type !== "tree") {
    return false;
  }
  const oidByteLen = treeOid.length / 2;
  if (oidByteLen !== 20 && oidByteLen !== 32) {
    return false;
  }
  let offset = 0;
  const body = tree.body;
  while (offset < body.length) {
    const sp = body.indexOf(0x20, offset);
    if (sp < 0) {
      return false;
    }
    const mode = body.toString("utf8", offset, sp);
    const nul = body.indexOf(0, sp + 1);
    if (nul < 0 || nul + 1 + oidByteLen > body.length) {
      return false;
    }
    const name = body.toString("utf8", sp + 1, nul);
    const hash = body.subarray(nul + 1, nul + 1 + oidByteLen).toString("hex");
    offset = nul + 1 + oidByteLen;
    const rel = prefix ? `${prefix}/${name}` : name;
    if (mode === "40000" || mode === "040000") {
      if (!appendLsTreeRecursive(gitDir, hash, rel, lines)) {
        return false;
      }
    } else {
      // git ls-tree -r prints 6-digit modes (100644 / 100755 / 120000 / 160000).
      const normalizedMode =
        mode === "40000" ? "040000" : mode.length < 6 ? mode.padStart(6, "0") : mode;
      const type = mode === "160000" ? "commit" : "blob";
      lines.push(`${normalizedMode} ${type} ${hash}\t${rel}`);
    }
  }
  return true;
}

export async function gitAsync(args: string[], opts: GitRunOptions): Promise<GitResult> {
  const stdin =
    isRuntimeString(opts.stdin) ? Buffer.from(opts.stdin, "utf8") : opts.stdin;
  const r = await runGitRawAsync(args, { cwd: opts.cwd, stdin, env: opts.env });
  return {
    status: r.status,
    stdout: r.stdout.toString("utf8"),
    stderr: r.stderr,
  };
}

/**
 * Streaming twin of gitAsync. Decoded stdout text is delivered to onText as it
 * arrives and is never accumulated, so a `git status` over a worktree with a
 * million entries costs one chunk instead of the whole output. StringDecoder
 * guarantees each delivered chunk ends on a whole code point, so callers may
 * split, escape, or hash chunks without corrupting multi-byte characters.
 */
export async function gitStreamAsync(
  args: string[],
  opts: GitRunOptions,
  onText: (text: string) => void,
): Promise<{ status: number; stderr: string }> {
  const stdin = isRuntimeString(opts.stdin) ? Buffer.from(opts.stdin, "utf8") : opts.stdin;
  const decoder = new StringDecoder("utf8");
  const result = await runGitStreamAsync(args, { cwd: opts.cwd, stdin, env: opts.env }, (chunk) => {
    const text = decoder.write(chunk);
    if (text.length > 0) {
      onText(text);
    }
  });
  const tail = decoder.end();
  if (tail.length > 0) {
    onText(tail);
  }
  return result;
}

type GitBufResultContract = { status: number; stdout: Buffer; stderr: string };
export function gitBuf(args: string[], opts: GitRunOptions): GitBufResultContract {
  const stdin = isRuntimeString(opts.stdin) ? Buffer.from(opts.stdin, "utf8") : opts.stdin;
  const r = runGitRaw(args, { cwd: opts.cwd, stdin, env: opts.env });
  return {
    status: r.status,
    stdout: r.stdout,
    stderr: r.stderr,
  };
}

// Buffer-returning async twin of gitBuf. The async backend streams stdout with
// no fixed spawnSync buffer cap, so this is the safe primitive when a single
// git invocation can emit more than the 256MiB sync cap. Unlike gitAsync it
// keeps stdout as raw bytes so binary blob content is not corrupted by a utf8
// round trip.
export async function gitBufAsync(args: string[], opts: GitRunOptions): Promise<{ status: number; stdout: Buffer; stderr: string }> {
  const stdin = isRuntimeString(opts.stdin) ? Buffer.from(opts.stdin, "utf8") : opts.stdin;
  const r = await runGitRawAsync(args, { cwd: opts.cwd, stdin, env: opts.env });
  return {
    status: r.status,
    stdout: r.stdout,
    stderr: r.stderr,
  };
}

/**
 * git hash-object -w --stdin → blob sha. Writes blob to user's git object
 * store. (Note: per I2 this is allowed as a "normal git operation". The blob
 * becomes reachable only when we wire it into a tree → commit → ref update.)
 *
 * Use this only for synthetic content that is already in Git's stored form. For
 * worktree bytes destined for a real repo path, use hashObjectForPath instead.
 */
export function hashObjectStdin(content: Buffer, cwd: string): string {
  // No path/clean filters: store blob bytes as-is (same contract as hashObjectWrite).
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const oid = hashBlob(content);
      writeLoose(mainGitDir(cwd), oid, "blob", content);
      return oid;
    } catch {
      // Fall through to git.
    }
  }
  const r = gitBuf(["hash-object", "-w", "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}

export function assertRepoRelativePath(repoRelPath: string): void {
  if (
    repoRelPath === "" ||
    path.isAbsolute(repoRelPath) ||
    repoRelPath.includes("\\") ||
    repoRelPath.includes("\0")
  ) {
    throw new Error(`invalid repo-relative git path: ${JSON.stringify(repoRelPath)}`);
  }
}

export function hashObjectForPath(content: Buffer, cwd: string, repoRelPath: string): string {
  assertRepoRelativePath(repoRelPath);
  const r = gitBuf(["hash-object", "-w", `--path=${repoRelPath}`, "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed for ${repoRelPath}: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}

function quoteGitStdinPath(repoRelPath: string): string {
  const quoted = ['"'];
  for (const byte of Buffer.from(repoRelPath, "utf8")) {
    switch (byte) {
      case 0x07:
        quoted.push("\\a");
        break;
      case 0x08:
        quoted.push("\\b");
        break;
      case 0x09:
        quoted.push("\\t");
        break;
      case 0x0a:
        quoted.push("\\n");
        break;
      case 0x0b:
        quoted.push("\\v");
        break;
      case 0x0c:
        quoted.push("\\f");
        break;
      case 0x0d:
        quoted.push("\\r");
        break;
      case 0x22:
        quoted.push('\\"');
        break;
      case 0x5c:
        quoted.push("\\\\");
        break;
      default:
        if (byte < 0x20 || byte >= 0x7f) {
          quoted.push(`\\${byte.toString(8).padStart(3, "0")}`);
        } else {
          quoted.push(String.fromCharCode(byte));
        }
    }
  }
  quoted.push('"');
  return quoted.join("");
}

/**
 * Hash and write many worktree files in ONE `git hash-object -w --stdin-paths`
 * spawn. git re-reads each path and applies the same per-path gitattributes and
 * clean filters as hashObjectForPath, so the stored oid is identical. Returns
 * oids in input order. Use ONLY for paths whose committed bytes equal the
 * on-disk file; chunk-materialized content must still go through
 * hashObjectForPath with its explicit buffer.
 */
export function hashObjectWriteBatch(repoRelPaths: string[], cwd: string): string[] {
  if (repoRelPaths.length === 0) {
    return [];
  }
  for (const p of repoRelPaths) {
    assertRepoRelativePath(p);
  }
  const stdin = repoRelPaths.map(quoteGitStdinPath).join("\n") + "\n";
  const r = gitBuf(["-c", "core.longpaths=true", "hash-object", "-w", "--stdin-paths"], { cwd, stdin });
  if (r.status !== 0) {
    throw new Error(`git hash-object --stdin-paths failed: ${r.stderr}`);
  }
  const oids = r.stdout.toString("utf8").split("\n").map((s) => s.trim()).filter(Boolean);
  if (oids.length !== repoRelPaths.length) {
    throw new Error(`git hash-object --stdin-paths returned ${oids.length} oids for ${repoRelPaths.length} paths`);
  }
  return oids;
}

/**
 * Async twin of hashObjectWriteBatch. git reads and hashes every listed path,
 * which on a large changelist streams gigabytes and takes minutes. Routing that
 * through the async backend keeps the Node event loop free while git runs in the
 * child process, so a lock held across the hash keeps its proper-lockfile
 * heartbeat alive and cannot be stolen as stale. The stored oids are identical
 * to the synchronous primitive.
 */
export async function hashObjectWriteBatchAsync(repoRelPaths: string[], cwd: string): Promise<string[]> {
  if (repoRelPaths.length === 0) {
    return [];
  }
  for (const p of repoRelPaths) {
    assertRepoRelativePath(p);
  }
  const stdin = repoRelPaths.map(quoteGitStdinPath).join("\n") + "\n";
  const r = await gitBufAsync(["-c", "core.longpaths=true", "hash-object", "-w", "--stdin-paths"], { cwd, stdin });
  if (r.status !== 0) {
    throw new Error(`git hash-object --stdin-paths failed: ${r.stderr}`);
  }
  const oids = r.stdout.toString("utf8").split("\n").map((s) => s.trim()).filter(Boolean);
  if (oids.length !== repoRelPaths.length) {
    throw new Error(`git hash-object --stdin-paths returned ${oids.length} oids for ${repoRelPaths.length} paths`);
  }
  return oids;
}

/**
 * git hash-object --stdin → blob sha WITHOUT writing the object. Uses the
 * repo's configured object format (sha1 or sha256), so the result is byte
 * identical to `git hash-object` and to blob ids git reports. Pure compute:
 * safe for read-only commands that must not mutate the object store.
 */
export function hashObjectNoWrite(content: Buffer, _cwd: string): string {
  // No path/filter: oid is pure content hash. Keep cwd for call-site parity.
  return hashBlob(content);
}

function assertHashObjectBatchPath(repoRelPath: string): void {
  if (
    repoRelPath === "" ||
    path.isAbsolute(repoRelPath) ||
    repoRelPath.includes("\\") ||
    repoRelPath.includes("\0") ||
    repoRelPath.includes("\r") ||
    repoRelPath.includes("\n") ||
    repoRelPath.startsWith("\"") ||
    repoRelPath.split("/").some((segment) => segment === "" || segment === "." || segment === "..")
  ) {
    throw new Error(`invalid hash-object batch path: ${JSON.stringify(repoRelPath)}`);
  }
}

/**
 * Read many worktree files through one `git hash-object --stdin-paths` spawn.
 * The missing `-w` is intentional: status uses this only to compare the
 * filtered worktree bytes with HEAD and must never write the object store.
 */
export function hashObjectNoWriteBatch(repoRelPaths: string[], cwd: string): string[] {
  if (repoRelPaths.length === 0) {
    return [];
  }
  for (const repoRelPath of repoRelPaths) {
    assertHashObjectBatchPath(repoRelPath);
  }
  // Real disk: hash worktree bytes in-process when clean is identity or when only
  // global autocrlf clean applies (same gate as hashObjectForPathNoWrite).
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    const raw = worktreeBlobHashIsRaw(cwd);
    const autocrlfOnly = !raw && canInProcessAutocrlfClean(cwd);
    const simpleAttrs = !raw && !autocrlfOnly && canHashWorktreeInProcess(cwd);
    if (raw || autocrlfOnly || simpleAttrs) {
      try {
        return repoRelPaths.map((rel) => {
          const abs = path.join(cwd, ...rel.split("/"));
          const bytes = fs.readFileSync(abs);
          if (raw && !simpleAttrs) {
            return hashBlob(bytes);
          }
          if (autocrlfOnly) {
            return hashBlob(autocrlfCleanBytes(bytes));
          }
          const oid = hashWorktreeForCleanCompare(cwd, bytes, rel);
          if (oid === null) {
            throw new Error("in-process clean hash unsupported");
          }
          return oid;
        });
      } catch {
        // Fall through to git.
      }
    }
  }
  const r = gitBuf(["hash-object", "--stdin-paths"], {
    cwd,
    stdin: `${repoRelPaths.join("\n")}\n`,
  });
  if (r.status !== 0) {
    throw new Error(`git hash-object --stdin-paths failed: ${r.stderr}`);
  }
  const lines = r.stdout.toString("utf8").split(/\r?\n/);
  if (lines.at(-1) === "") {
    lines.pop();
  }
  const objectIdPattern = /^[0-9a-f]{40}(?:[0-9a-f]{24})?$/;
  if (lines.length !== repoRelPaths.length || lines.some((line) => !objectIdPattern.test(line))) {
    throw new Error(`git hash-object --stdin-paths returned ${lines.length} valid oids for ${repoRelPaths.length} paths`);
  }
  return lines;
}

/**
 * git hash-object -w --stdin → blob sha, storing the bytes verbatim with NO
 * clean filter or eol conversion applied (no --path). Use this to stage content
 * that is ALREADY in git's stored/blob form so it can be smudged back out with
 * catFileFiltered. Passing such bytes through hashObjectForPath instead would
 * clean them a second time, corrupting content under a non-idempotent custom
 * clean filter.
 */
export function hashObjectWrite(content: Buffer, cwd: string): string {
  // No clean filter on this path (--stdin without --path): store blob bytes as-is.
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const oid = hashBlob(content);
      writeLoose(mainGitDir(cwd), oid, "blob", content);
      return oid;
    } catch {
      // Fall through to git.
    }
  }
  const r = gitBuf(["hash-object", "-w", "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}

export function hashObjectForPathNoWrite(content: Buffer, cwd: string, repoRelPath: string): string {
  assertRepoRelativePath(repoRelPath);
  // Real disk only. MemoryPal keeps the git path so its filter stack stays one
  // source of truth with production under hosted backends.
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    // Identity, global autocrlf, or simple text/eol attrs — path selects the clean.
    const via = hashWorktreeForCleanCompare(cwd, content, repoRelPath);
    if (via !== null) {
      return via;
    }
  }
  const r = gitBuf(["hash-object", `--path=${repoRelPath}`, "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed for ${repoRelPath}: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}

/** True when only core.autocrlf true|input can rewrite worktree bytes on clean. */
function canInProcessAutocrlfClean(repoRoot: string): boolean {
  const autocrlf = (bootstrapConfigEntry(repoRoot, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  if (autocrlf !== "true" && autocrlf !== "input") {
    return false;
  }
  const eol = (bootstrapConfigEntry(repoRoot, "core.eol")?.value ?? "").trim().toLowerCase();
  if (eol !== "" && eol !== "native" && eol !== "lf") {
    return false;
  }
  let gitDir: string;
  try {
    gitDir = mainGitDir(repoRoot);
  } catch {
    return false;
  }
  if (fs.existsSync(path.join(repoRoot, ".gitattributes"))) {
    return false;
  }
  if (fs.existsSync(path.join(gitDir, "info", "attributes"))) {
    return false;
  }
  return true;
}

/**
 * Git's default text clean under autocrlf: CRLF and lone CR become LF. A NUL in
 * the first 8KiB marks the buffer binary (git's heuristic) and skips conversion.
 */
function autocrlfCleanBytes(content: Buffer): Buffer {
  const probe = content.subarray(0, Math.min(content.length, 8000));
  if (probe.includes(0)) {
    return content;
  }
  const out = Buffer.allocUnsafe(content.length);
  let w = 0;
  for (let i = 0; i < content.length; i += 1) {
    const b = content[i];
    if (b === 0x0d) {
      const next = i + 1 < content.length ? content[i + 1] : -1;
      if (next === 0x0a) {
        out[w++] = 0x0a;
        i += 1;
      } else {
        out[w++] = 0x0a;
      }
      continue;
    }
    out[w++] = b;
  }
  return out.subarray(0, w);
}

/**
 * Read the git index and return case-only path collisions among tracked
 * entries. Real-disk repos parse `.git/index` via fs (no spawn). MemoryPal
 * repos and unreadable indexes fall back to `git ls-files -s`. Returns an
 * empty array when neither path can be read so callers never act on a partial
 * view. Detection only, no mutation.
 */
export function caseCollidingEntries(repoRoot: string): CaseCollision[] {
  const backend = requireGitBackend();
  if (backend.hasRepo?.(repoRoot) !== true) {
    try {
      const fromIndex = readIndexPathBlobs(repoRoot);
      if (fromIndex) {
        return parseCaseCollisions(fromIndex);
      }
    } catch {
      // Fall through to git for identical empty/partial behavior.
    }
  }
  const result = git(["ls-files", "-s"], { cwd: repoRoot });
  if (result.status !== 0) {
    return [];
  }
  const entries: CaseVariant[] = [];
  for (const line of result.stdout.split("\n")) {
    if (!line) {
      continue;
    }
    const tab = line.indexOf("\t");
    if (tab < 0) {
      continue;
    }
    // git ls-files -s columns: <mode> <blob> <stage>\t<path>
    const meta = line.slice(0, tab).split(/\s+/);
    const p = line.slice(tab + 1);
    const blob = meta[1] ?? "";
    entries.push({ path: p, blob });
  }
  return parseCaseCollisions(entries);
}

/**
 * Return the path of the collision variant that does not match the single
 * physical file. A case-insensitive filesystem materializes one file for the
 * whole group, so hashing any variant's path yields that file's blob. The
 * variant whose committed blob differs from it is the one git reports dirty and
 * the one the user must `sd revert <path> -f`. Falls back to the first variant
 * when the physical file cannot be hashed.
 */
export function dirtyCollisionVariant(repoRoot: string, collision: CaseCollision): string {
  // When higher-scope config is nullified and local autocrlf/eol do not enable
  // conversion, the worktree bytes are the blob bytes. Hash in-process and skip
  // `hash-object -- <path>` (case-collision status path pays this once per
  // invocation). Any filter risk falls back to the git spawn.
  let physicalHash: string | null = null;
  if (worktreeBlobHashIsRaw(repoRoot)) {
    try {
      const rel = collision.variants[0].path;
      const abs = path.join(repoRoot, ...rel.split("/"));
      physicalHash = hashBlob(fs.readFileSync(abs));
    } catch {
      physicalHash = null;
    }
  }
  if (physicalHash === null) {
    const probe = git(["hash-object", "--", collision.variants[0].path], { cwd: repoRoot });
    if (probe.status !== 0) {
      return collision.variants[0].path;
    }
    physicalHash = probe.stdout.trim();
  }
  const dirty = collision.variants.find((v) => v.blob !== physicalHash);
  return (dirty ?? collision.variants[0]).path;
}

export function worktreeBlobHashIsRaw(repoRoot: string): boolean {
  const autocrlf = (bootstrapConfigEntry(repoRoot, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  if (autocrlf === "true" || autocrlf === "input") {
    return false;
  }
  const eol = (bootstrapConfigEntry(repoRoot, "core.eol")?.value ?? "").trim().toLowerCase();
  if (eol === "crlf") {
    return false;
  }
  return true;
}

/**
 * True when attribute files are absent or only simple text/eol rules (exact
 * path or `*`). filter=/ident/globs force git — same gate as catFileFilteredViaFs.
 */
function canProcessSimpleTextEolAttrs(cwd: string): boolean {
  try {
    const gitDir = mainGitDir(cwd);
    // Empty path never matches a rule; unsupported still fires on bad attrs.
    return simpleTextEolAttrs(cwd, gitDir, "") !== "unsupported";
  } catch {
    return false;
  }
}

/** FS status/diff may inspect worktree when clean is identity, autocrlf-only, or simple text/eol attrs. */
function canHashWorktreeInProcess(cwd: string): boolean {
  if (worktreeBlobHashIsRaw(cwd) || canInProcessAutocrlfClean(cwd)) {
    return true;
  }
  // ftxt-autocrlf seed: autocrlf=true + `.gitattributes` text/eol only.
  const autocrlf = (bootstrapConfigEntry(cwd, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  if (autocrlf !== "true" && autocrlf !== "input") {
    return false;
  }
  return canProcessSimpleTextEolAttrs(cwd);
}

/** Hash worktree bytes as git clean would (diff / HEAD equality). Path selects text/eol attrs. */
function hashWorktreeForCleanCompare(cwd: string, content: Buffer, repoRelPath = ""): string | null {
  try {
    const gitDir = mainGitDir(cwd);
    const attr = simpleTextEolAttrs(cwd, gitDir, repoRelPath);
    if (attr === "unsupported") {
      return null;
    }
    if (attr === null) {
      if (worktreeBlobHashIsRaw(cwd)) {
        return hashBlob(content);
      }
      if (canInProcessAutocrlfClean(cwd)) {
        return hashBlob(autocrlfCleanBytes(content));
      }
      return null;
    }
    // -text / binary: clean is identity even under autocrlf=true.
    if (attr.text === false) {
      return hashBlob(content);
    }
    // text (+ optional eol): git normalizes CRLF/CR → LF on clean.
    if (attr.text === true || attr.eol) {
      return hashBlob(autocrlfCleanBytes(content));
    }
    // Attr file present but no match for this path: global rules.
    if (worktreeBlobHashIsRaw(cwd)) {
      return hashBlob(content);
    }
    const autocrlf = (bootstrapConfigEntry(cwd, "core.autocrlf")?.value ?? "").trim().toLowerCase();
    if (autocrlf === "true" || autocrlf === "input") {
      return hashBlob(autocrlfCleanBytes(content));
    }
    return hashBlob(content);
  } catch {
    return null;
  }
}

/**
 * autocrlf=true smudge: LF → CRLF for text. Binary (NUL in first 8KiB) unchanged.
 * Leaves existing CRLF pairs intact.
 */
function autocrlfSmudgeBytes(content: Buffer): Buffer {
  const probe = content.subarray(0, Math.min(content.length, 8000));
  if (probe.includes(0)) {
    return content;
  }
  let extra = 0;
  for (let i = 0; i < content.length; i += 1) {
    if (content[i] === 0x0a && (i === 0 || content[i - 1] !== 0x0d)) {
      extra += 1;
    }
  }
  if (extra === 0) {
    return content;
  }
  const out = Buffer.allocUnsafe(content.length + extra);
  let w = 0;
  for (let i = 0; i < content.length; i += 1) {
    const b = content[i];
    if (b === 0x0a && (i === 0 || content[i - 1] !== 0x0d)) {
      out[w++] = 0x0d;
      out[w++] = 0x0a;
    } else {
      out[w++] = b;
    }
  }
  return out.subarray(0, w);
}

/**
 * Worktree dirty vs index for status Y. Status compares smudge form under
 * autocrlf=true (LF blob → CRLF worktree); clean-hash equality is for diff.
 * null → packed/missing blob or unsupported filter; caller falls through to git.
 */
function worktreeDirtyVsIndexBlob(cwd: string, gitDir: string, abs: string, indexOid: string): boolean | null {
  let work: Buffer;
  try {
    work = fs.readFileSync(abs);
  } catch {
    return null;
  }
  const repoRel = path.relative(cwd, abs).split(path.sep).join("/");
  const attr = simpleTextEolAttrs(cwd, gitDir, repoRel);
  if (attr === "unsupported") {
    return null;
  }
  const obj = readLoose(gitDir, indexOid.toLowerCase());
  if (!obj || obj.type !== "blob") {
    return null;
  }
  const autocrlf = (bootstrapConfigEntry(cwd, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  let expected: Buffer;
  if (attr === null) {
    if (worktreeBlobHashIsRaw(cwd)) {
      return hashBlob(work) !== indexOid.toLowerCase();
    }
    if (!canInProcessAutocrlfClean(cwd)) {
      return null;
    }
    // input: smudge is identity; true: LF→CRLF text smudge.
    expected = autocrlf === "true" ? autocrlfSmudgeBytes(obj.body) : obj.body;
  } else if (attr.text === false) {
    expected = obj.body;
  } else if (attr.eol === "crlf") {
    expected = autocrlfSmudgeBytes(obj.body);
  } else if (attr.eol === "lf") {
    expected = obj.body;
  } else if (attr.text === true) {
    expected = autocrlf === "true" ? autocrlfSmudgeBytes(obj.body) : obj.body;
  } else if (worktreeBlobHashIsRaw(cwd)) {
    return hashBlob(work) !== indexOid.toLowerCase();
  } else if (autocrlf === "true") {
    expected = autocrlfSmudgeBytes(obj.body);
  } else if (autocrlf === "input" || canInProcessAutocrlfClean(cwd)) {
    expected = obj.body;
  } else {
    return null;
  }
  return !work.equals(expected);
}

/**
 * `git status --porcelain=v1 -z --no-renames --untracked-files=all` when clean
 * filters are off or only global autocrlf, and the object graph is loose.
 * Returns null to keep git.
 */
export function statusPorcelainV1ZViaFs(cwd: string): GitResult | null {
  if (!canHashWorktreeInProcess(cwd)) {
    return null;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return null;
  }
  let headSha: string | null;
  try {
    headSha = readHeadDirect(cwd).sha;
  } catch {
    return null;
  }
  let gitDir: string;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return null;
  }
  let ignoreMatcher: GitIgnoreMatcher;
  try {
    ignoreMatcher = createGitIgnoreMatcher(cwd, gitDir);
  } catch {
    return null;
  }
  const headBlobs =
    headSha && CONCRETE_OBJECT_ID.test(headSha) ? listCommitBlobPaths(gitDir, headSha) : new Map<string, string>();
  if (headBlobs === null) {
    return null;
  }
  const indexEntries = readIndexPathBlobs(cwd);
  if (!indexEntries) {
    return null;
  }
  const indexMap = new Map(indexEntries.map((e) => [e.path, e.blob]));
  const parts: string[] = [];
  const tracked = new Set<string>([...indexMap.keys(), ...headBlobs.keys()]);
  for (const rel of [...tracked].sort()) {
    const abs = path.join(cwd, ...rel.split("/"));
    const indexOid = indexMap.get(rel);
    const headOid = headBlobs.get(rel);
    let workExists = false;
    try {
      if (fs.existsSync(abs) && fs.statSync(abs).isFile()) {
        workExists = true;
      }
    } catch {
      return null;
    }
    let x = " ";
    let y = " ";
    if (indexOid === undefined) {
      // Not in index: deleted from index if still in HEAD, else skip (untracked handled below).
      if (headOid !== undefined) {
        x = "D";
      } else {
        continue;
      }
    } else if (headOid === undefined) {
      x = "A";
    } else if (indexOid !== headOid) {
      x = "M";
    }
    if (indexOid !== undefined) {
      if (!workExists) {
        y = "D";
      } else {
        const dirty = worktreeDirtyVsIndexBlob(cwd, gitDir, abs, indexOid);
        if (dirty === null) {
          return null;
        }
        if (dirty) {
          y = "M";
        }
      }
    }
    if (x !== " " || y !== " ") {
      parts.push(`${x}${y} ${rel}`);
    }
  }
  // Untracked files (not in index). Skip .git and nested repos.
  const untracked: string[] = [];
  const walk = (dirAbs: string, relPrefix: string): boolean => {
    let ents: import("node:fs").Dirent[];
    try {
      ents = fs.readdirSync(dirAbs, { withFileTypes: true });
    } catch {
      return false;
    }
    for (const ent of ents) {
      if (ent.name === ".git" || ent.name === ".sd") {
        continue;
      }
      const rel = relPrefix ? `${relPrefix}/${ent.name}` : ent.name;
      const child = path.join(dirAbs, ent.name);
      if (ent.isDirectory()) {
        if (ignoreMatcher.isIgnored(rel, true)) {
          continue;
        }
        if (!walk(child, rel)) {
          return false;
        }
      } else if (ent.isFile()) {
        if (!indexMap.has(rel) && !ignoreMatcher.isIgnored(rel, false)) {
          untracked.push(rel);
        }
      }
    }
    return true;
  };
  if (!walk(cwd, "")) {
    return null;
  }
  untracked.sort();
  for (const rel of untracked) {
    parts.push(`?? ${rel}`);
  }
  return { status: 0, stdout: parts.length > 0 ? `${parts.join("\0")}\0` : "", stderr: "" };
}

/**
 * `git status --porcelain=v2 --branch -z ...` when clean is identity or only
 * global autocrlf, and the object graph is loose. Emits branch headers plus
 * ordinary/untracked entries with enough mode/oid fields for
 * phantomEditPathsFromStatus. null → keep git.
 */
export function statusBranchV2ZViaFs(cwd: string): GitResult | null {
  if (!canHashWorktreeInProcess(cwd)) {
    return null;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return null;
  }
  type HeadValueContract = { sha: string | null; ref: string | null };
let head: HeadValueContract;
  try {
    head = readHeadDirect(cwd);
  } catch {
    return null;
  }
  let gitDir: string;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return null;
  }
  let ignoreMatcher: GitIgnoreMatcher;
  try {
    ignoreMatcher = createGitIgnoreMatcher(cwd, gitDir);
  } catch {
    return null;
  }
  const headMeta =
    head.sha && CONCRETE_OBJECT_ID.test(head.sha)
      ? listCommitBlobMeta(gitDir, head.sha)
      : new Map<string, { oid: string; mode: string }>();
  if (headMeta === null) {
    return null;
  }
  const indexEntries = readIndexPathBlobs(cwd);
  if (!indexEntries) {
    return null;
  }
  const indexMap = new Map(indexEntries.map((e) => [e.path, e]));
  const parts: string[] = [];
  const oid = head.sha && CONCRETE_OBJECT_ID.test(head.sha) ? head.sha : "(unknown)";
  parts.push(`# branch.oid ${oid}`);
  if (head.ref) {
    const short = head.ref.startsWith("refs/heads/") ? head.ref.slice("refs/heads/".length) : head.ref;
    parts.push(`# branch.head ${short}`);
  } else {
    parts.push("# branch.head (detached)");
  }
  const tracked = new Set<string>([...indexMap.keys(), ...headMeta.keys()]);
  for (const rel of [...tracked].sort()) {
    const indexEnt = indexMap.get(rel);
    const headEnt = headMeta.get(rel);
    const abs = path.join(cwd, ...rel.split("/"));
    let workMode = "100644";
    let workExists = false;
    try {
      if (fs.existsSync(abs) && fs.statSync(abs).isFile()) {
        workExists = true;
        const st = fs.statSync(abs);
        workMode = (st.mode & 0o111) !== 0 ? "100755" : "100644";
      }
    } catch {
      return null;
    }
    let x = ".";
    let y = ".";
    if (indexEnt === undefined) {
      if (headEnt !== undefined) {
        x = "D";
      } else {
        continue;
      }
    } else if (headEnt === undefined) {
      x = "A";
    } else if (indexEnt.blob !== headEnt.oid) {
      x = "M";
    }
    if (indexEnt !== undefined) {
      if (!workExists) {
        y = "D";
      } else {
        const dirty = worktreeDirtyVsIndexBlob(cwd, gitDir, abs, indexEnt.blob);
        if (dirty === null) {
          return null;
        }
        if (dirty) {
          y = "M";
        }
      }
    }
    if (x === "." && y === ".") {
      continue;
    }
    const mH = headEnt?.mode ?? indexEnt?.mode ?? "100644";
    const mI = indexEnt?.mode ?? headEnt?.mode ?? "100644";
    const mW = workExists ? workMode : "000000";
    const hH = headEnt?.oid ?? "0".repeat((indexEnt?.blob ?? headEnt?.oid ?? "0".repeat(40)).length);
    const hI = indexEnt?.blob ?? "0".repeat(hH.length);
    // sub = N... (not a submodule); path is last field after eight tokens.
    parts.push(`1 ${x}${y} N... ${mH} ${mI} ${mW} ${hH} ${hI} ${rel}`);
  }
  const untracked: string[] = [];
  const walk = (dirAbs: string, relPrefix: string): boolean => {
    let ents: import("node:fs").Dirent[];
    try {
      ents = fs.readdirSync(dirAbs, { withFileTypes: true });
    } catch {
      return false;
    }
    for (const ent of ents) {
      if (ent.name === ".git" || ent.name === ".sd") {
        continue;
      }
      const rel = relPrefix ? `${relPrefix}/${ent.name}` : ent.name;
      const child = path.join(dirAbs, ent.name);
      if (ent.isDirectory()) {
        if (ignoreMatcher.isIgnored(rel, true)) {
          continue;
        }
        if (!walk(child, rel)) {
          return false;
        }
      } else if (ent.isFile()) {
        if (!indexMap.has(rel) && !ignoreMatcher.isIgnored(rel, false)) {
          untracked.push(rel);
        }
      }
    }
    return true;
  };
  if (!walk(cwd, "")) {
    return null;
  }
  untracked.sort();
  for (const rel of untracked) {
    parts.push(`? ${rel}`);
  }
  return { status: 0, stdout: parts.length > 0 ? `${parts.join("\0")}\0` : "", stderr: "" };
}

/**
 * Build a tree equal to `fromRef`'s tree with one entry removed, by staging
 * `fromRef` into a scratch index so the live index and worktree are never
 * touched. The scratch index makes the resulting tree deterministic from
 * `fromRef` regardless of any drift in the live index. Returns the tree sha.
 */
export function treeDroppingIndexEntry(repoRoot: string, fromRef: string, dropPath: string): string {
  // Same delete-edit shape as mergeCommits.buildTree: FS path seeds fromRef and
  // drops dropPath without scratch-index git when objects are loose.
  const scratchIndex = path.join(repoRoot, ".git", `sd-collision-${process.pid}-${Date.now()}.index`);
  return buildTree(repoRoot, fromRef, [{ path: dropPath, entry: null }], scratchIndex);
}

/**
 * Resync the live index to `ref` and refresh stat info, so a resolution that
 * moved HEAD no longer leaves the dropped entry lingering in the index. The
 * worktree is never touched. `update-index --refresh` may report paths needing
 * update, which is not an error here, so its status is ignored.
 */
export function resetIndexToRef(repoRoot: string, ref: string): void {
  // Prefer full DIRC rewrite from the ref tree when objects are loose. Worktree
  // stats fill the entries so a separate update-index --refresh is not needed.
  // Use the loose-only walker so a packed graph does not pay an ls-tree spawn
  // before falling through to read-tree.
  const ls = lsTreeRecursiveZViaLoose(ref, repoRoot);
  if (ls && ls.status === 0) {
    const entries: Array<{ mode: number; oidHex: string; path: string }> = [];
    let ok = true;
    for (const rec of ls.stdout.split("\0")) {
      if (!rec) {
        continue;
      }
      const tab = rec.indexOf("\t");
      if (tab < 0) {
        ok = false;
        break;
      }
      const meta = rec.slice(0, tab);
      const rel = rec.slice(tab + 1);
      const m = meta.match(/^(\d+) (\w+) ([0-9a-f]{40})$/i);
      if (!m || !rel) {
        ok = false;
        break;
      }
      const kind = m[2]!;
      if (kind !== "blob" && kind !== "commit") {
        continue;
      }
      entries.push({ mode: Number.parseInt(m[1]!, 8), oidHex: m[3]!.toLowerCase(), path: rel });
    }
    if (ok) {
      const written = writeFullIndexViaFs(repoRoot, entries);
      if (written && written.status === 0) {
        return;
      }
    }
  }
  const rt = git(["read-tree", ref], { cwd: repoRoot });
  if (rt.status !== 0) {
    throw new Error(`git read-tree ${ref} (live index) failed: ${rt.stderr.trim()}`);
  }
  git(["update-index", "-q", "--refresh"], { cwd: repoRoot });
}

/**
 * Repo-relative paths whose tracked content differs from HEAD, via ONE
 * `git diff --name-only -z HEAD` spawn. This is git's own content comparison
 * with clean filters and gitattributes applied, so unlike `git status` it is
 * immune to a stale index stat that reports a byte-identical file as modified.
 * Returns null when the diff spawn fails so callers never suppress a
 * possibly-real edit on error.
 */
export function modifiedAgainstHead(cwd: string): Set<string> | null {
  const viaFs = modifiedAgainstHeadViaFs(cwd);
  // Empty set is a successful FS answer (clean tree). Do not fall through to git.
  if (viaFs !== null) {
    return viaFs;
  }
  const r = git(["diff", "--no-renames", "--name-only", "-z", "HEAD"], { cwd });
  if (r.status !== 0) {
    return null;
  }
  const out = new Set<string>();
  for (const rel of r.stdout.split("\0")) {
    if (rel) {
      out.add(rel);
    }
  }
  return out;
}

/**
 * Compare worktree bytes to the HEAD tree without `git diff` when clean is
 * identity or only global autocrlf. Returns null when filters may rewrite or
 * any object is packed.
 */
function modifiedAgainstHeadViaFs(cwd: string): Set<string> | null {
  if (!canHashWorktreeInProcess(cwd)) {
    return null;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return null;
  }
  let headSha: string | null;
  try {
    headSha = readHeadDirect(cwd).sha;
  } catch {
    return null;
  }
  if (!headSha || !CONCRETE_OBJECT_ID.test(headSha)) {
    return null;
  }
  let gitDir: string;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return null;
  }
  const headBlobs = listCommitBlobPaths(gitDir, headSha);
  if (!headBlobs) {
    return null;
  }
  const indexEntries = readIndexPathBlobs(cwd);
  if (!indexEntries) {
    return null;
  }
  const paths = new Set<string>([...headBlobs.keys(), ...indexEntries.map((e) => e.path)]);
  const out = new Set<string>();
  for (const rel of paths) {
    const abs = path.join(cwd, ...rel.split("/"));
    let workOid: string | null = null;
    try {
      if (fs.existsSync(abs) && fs.statSync(abs).isFile()) {
        workOid = hashWorktreeForCleanCompare(cwd, fs.readFileSync(abs), rel);
        if (workOid === null) {
          // Cannot prove clean under filters: treat as modified so phantom
          // detection does not drop a real edit, and skip a full-tree git diff.
          out.add(rel);
          continue;
        }
      }
    } catch {
      out.add(rel);
      continue;
    }
    const headOid = headBlobs.get(rel) ?? null;
    if (workOid !== headOid) {
      out.add(rel);
    }
  }
  return out;
}

/** path → blob oid for every blob in a commit's tree. null if packed/missing. */
function listCommitBlobPaths(gitDir: string, commitSha: string): Map<string, string> | null {
  const meta = listCommitBlobMeta(gitDir, commitSha);
  if (!meta) {
    return null;
  }
  const out = new Map<string, string>();
  for (const [p, v] of meta) {
    out.set(p, v.oid);
  }
  return out;
}

/** path → {oid, mode} for every blob-like entry in a commit tree. */
function listCommitBlobMeta(
  gitDir: string,
  commitSha: string,
): Map<string, { oid: string; mode: string }> | null {
  const commit = readLoose(gitDir, commitSha.toLowerCase());
  if (!commit || commit.type !== "commit") {
    return null;
  }
  const treeMatch = commit.body.toString("utf8").match(/^tree ([0-9a-f]{40,64})/m);
  if (!treeMatch) {
    return null;
  }
  const out = new Map<string, { oid: string; mode: string }>();
  if (!walkTreeBlobs(gitDir, treeMatch[1], "", out)) {
    return null;
  }
  return out;
}

function walkTreeBlobs(
  gitDir: string,
  treeOid: string,
  prefix: string,
  out: Map<string, { oid: string; mode: string }>,
): boolean {
  const tree = readLoose(gitDir, treeOid.toLowerCase());
  if (!tree || tree.type !== "tree") {
    return false;
  }
  const oidByteLen = treeOid.length / 2;
  if (oidByteLen !== 20 && oidByteLen !== 32) {
    return false;
  }
  let offset = 0;
  const body = tree.body;
  while (offset < body.length) {
    const sp = body.indexOf(0x20, offset);
    if (sp < 0) {
      return false;
    }
    const modeRaw = body.toString("utf8", offset, sp);
    const mode = modeRaw.length >= 6 ? modeRaw.slice(-6) : modeRaw.padStart(6, "0");
    const nul = body.indexOf(0, sp + 1);
    if (nul < 0 || nul + 1 + oidByteLen > body.length) {
      return false;
    }
    const name = body.toString("utf8", sp + 1, nul);
    const hash = body.subarray(nul + 1, nul + 1 + oidByteLen).toString("hex");
    offset = nul + 1 + oidByteLen;
    const rel = prefix ? `${prefix}/${name}` : name;
    if (modeRaw === "40000" || modeRaw === "040000" || mode === "040000") {
      if (!walkTreeBlobs(gitDir, hash, rel, out)) {
        return false;
      }
    } else if (modeRaw.startsWith("100") || mode.startsWith("100")) {
      out.set(rel, { oid: hash, mode: mode.startsWith("100") ? mode : modeRaw.padStart(6, "0") });
    } else if (modeRaw === "120000" || modeRaw === "160000" || mode === "120000" || mode === "160000") {
      out.set(rel, { oid: hash, mode: modeRaw.length >= 6 ? modeRaw.slice(-6) : modeRaw.padStart(6, "0") });
    }
  }
  return true;
}

/**
 * `git diff --cached --name-only -z` when HEAD is loose and the index is readable.
 * Compares stage-0 index blobs to the HEAD tree only (no worktree).
 */
export function diffCachedNamesZViaFs(cwd: string): GitResult | null {
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  try {
    const headSha = readHeadDirect(cwd).sha;
    if (!headSha || !CONCRETE_OBJECT_ID.test(headSha)) {
      return null;
    }
    const headBlobs = listCommitBlobPaths(mainGitDir(cwd), headSha);
    if (!headBlobs) {
      return null;
    }
    const indexEntries = readIndexPathBlobs(cwd);
    if (!indexEntries) {
      return null;
    }
    const indexMap = new Map(indexEntries.map((e) => [e.path, e.blob]));
    const names: string[] = [];
    const paths = new Set<string>([...indexMap.keys(), ...headBlobs.keys()]);
    for (const p of [...paths].sort()) {
      const i = indexMap.get(p);
      const h = headBlobs.get(p);
      if (i === h) {
        continue;
      }
      // Staged add/modify/delete all surface as a name in --cached --name-only.
      names.push(p);
    }
    return { status: 0, stdout: names.length > 0 ? `${names.join("\0")}\0` : "", stderr: "" };
  } catch {
    return null;
  }
}

/**
 * Tree-to-tree `diff -z --name-status --no-renames left right` when both commits
 * are fully loose. null → keep git.
 */
export function diffNameStatusZBetweenViaFs(left: string, right: string, cwd: string): GitResult | null {
  if (!CONCRETE_OBJECT_ID.test(left) || !CONCRETE_OBJECT_ID.test(right)) {
    return null;
  }
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  try {
    const gitDir = mainGitDir(cwd);
    const a = listCommitBlobPaths(gitDir, left);
    const b = listCommitBlobPaths(gitDir, right);
    if (!a || !b) {
      return null;
    }
    const paths = new Set<string>([...a.keys(), ...b.keys()]);
    const parts: string[] = [];
    for (const p of [...paths].sort()) {
      const leftOid = a.get(p);
      const rightOid = b.get(p);
      if (leftOid === rightOid) {
        continue;
      }
      if (leftOid === undefined) {
        parts.push("A", p);
      } else if (rightOid === undefined) {
        parts.push("D", p);
      } else {
        parts.push("M", p);
      }
    }
    return { status: 0, stdout: parts.length > 0 ? `${parts.join("\0")}\0` : "", stderr: "" };
  } catch {
    return null;
  }
}

/**
 * From candidate paths that git status flagged as edits, return the subset that
 * is NOT a real edit: byte-identical to HEAD after filters, i.e. a phantom from
 * a stale index stat. Such a phantom has an empty `sd diff`, so auto-opening it
 * yields a no-op record that `sd revert` clears yet the next command
 * re-discovers. editRels must be repo-relative forward-slash paths (git status
 * form). Costs ONE `git diff` spawn only when editRels is non-empty; on any
 * diff failure nothing is suppressed, so a possibly-real edit is never dropped.
 */
export function phantomEditPaths(cwd: string, editRels: string[]): Set<string> {
  const phantoms = new Set<string>();
  if (editRels.length === 0) {
    return phantoms;
  }
  const realEdits = modifiedAgainstHead(cwd);
  if (realEdits === null) {
    return phantoms;
  }
  for (const rel of editRels) {
    if (!realEdits.has(rel)) {
      phantoms.add(rel);
    }
  }
  return phantoms;
}

export interface StatusV2EditMetadata {
  path: string;
  xy: string;
  mH?: string;
  mI?: string;
  mW?: string;
  hH?: string;
  hI?: string;
}

/**
 * Classify status-v2 ordinary worktree edits by their filtered OID and mode.
 * Only the A-prime shape (an ordinary edit with an index equal to HEAD) is
 * hashed. Any unsafe or incomplete metadata takes the existing full-diff path.
 */
export function phantomEditPathsFromStatus(cwd: string, edits: StatusV2EditMetadata[]): Set<string> {
  if (edits.length === 0) {
    return new Set<string>();
  }
  const regularModes = new Set(["100644", "100755"]);
  const candidates: StatusV2EditMetadata[] = [];
  for (const edit of edits) {
    const worktreeChanged = edit.xy.length >= 2 && edit.xy[1] !== "." && edit.xy[1] !== " ";
    const safeIndexHead =
      edit.mH !== undefined &&
      edit.mI !== undefined &&
      edit.hH !== undefined &&
      edit.hI !== undefined &&
      edit.mH === edit.mI &&
      edit.hH === edit.hI &&
      /^[0-9a-f]{40}(?:[0-9a-f]{24})?$/.test(edit.hH);
    const supportedModes =
      regularModes.has(edit.mH ?? "") &&
      regularModes.has(edit.mI ?? "") &&
      regularModes.has(edit.mW ?? "");
    if (!worktreeChanged || !safeIndexHead || !supportedModes) {
      return phantomEditPaths(cwd, edits.map(({ path }) => path));
    }
    candidates.push(edit);
  }

  let worktreeOids: string[];
  try {
    worktreeOids = hashObjectNoWriteBatch(candidates.map(({ path }) => path), cwd);
  } catch {
    return phantomEditPaths(cwd, edits.map(({ path }) => path));
  }

  const phantoms = new Set<string>();
  for (let i = 0; i < candidates.length; i += 1) {
    const edit = candidates[i];
    if (worktreeOids[i] === edit.hH && edit.mW === edit.mH) {
      phantoms.add(edit.path);
    }
  }
  return phantoms;
}

/**
 * The subset of `repoRelPaths` whose checked-out bytes can differ from their
 * stored blob, so a caller comparing against the working tree must read them
 * through the smudge filter instead of raw.
 *
 * Deciding this is worth one spawn because `cat-file --batch --filters` can
 * stream path-specific requests; paths unsafe for its newline/whitespace
 * framing still use the per-file reader. On a repo with no eol conversion, no
 * LFS and no attribute-driven filter the smudge is the identity, so the raw
 * batched read is already correct and the caller keeps it. `check-attr` answers
 * for every path in a single invocation, so the probe costs a fixed spawn
 * rather than one per path.
 *
 * A path is affected when a filter or ident attribute applies, when an eol or
 * text attribute applies (git converts line endings on checkout for those), or
 * when `core.autocrlf`/`core.eol` is configured, which reaches every path git
 * detects as text. An explicit `-text` path is binary to git and is never
 * converted, so it stays on the fast path even under autocrlf.
 */
export function filterAffectedPaths(repoRoot: string, repoRelPaths: string[]): Set<string> {
  const affected = new Set<string>();
  const paths = [...new Set(repoRelPaths)].filter((p) => p.length > 0 && !p.includes("\0"));
  if (paths.length === 0) {
    return affected;
  }
  const autocrlf = (bootstrapConfigEntry(repoRoot, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  const eolConfig = (bootstrapConfigEntry(repoRoot, "core.eol")?.value ?? "").trim().toLowerCase();
  const conversionConfigured =
    autocrlf === "true" || autocrlf === "input" || (eolConfig !== "" && eolConfig !== "native");

  // No global conversion and no attribute files: check-attr would only report
  // unspecified, so every path is raw. Skip the spawn.
  if (!conversionConfigured) {
    let gitDir: string | null = null;
    try {
      gitDir = mainGitDir(repoRoot);
    } catch {
      gitDir = null;
    }
    const attrFiles = [
      path.join(repoRoot, ".gitattributes"),
      ...(gitDir ? [path.join(gitDir, "info", "attributes")] : []),
    ];
    if (attrFiles.every((f) => !fs.existsSync(f))) {
      return affected;
    }
  }

  const attrs = ["filter", "ident", "text", "eol"];
  const r = gitBuf(["check-attr", "--stdin", "-z", ...attrs], {
    cwd: repoRoot,
    stdin: Buffer.from(paths.join("\0"), "utf8"),
  });
  if (r.status !== 0) {
    // Never suppress on a failed probe: treat every path as filtered so a
    // comparison is correct at the old cost rather than fast and wrong.
    for (const p of paths) {
      affected.add(p);
    }
    return affected;
  }

  // -z output is a flat NUL-separated stream of path, attribute, value triples.
  const fields = r.stdout.toString("utf8").split("\0");
  const seen = new Map<string, Map<string, string>>();
  for (let i = 0; i + 2 < fields.length; i += 3) {
    const [p, attr, value] = [fields[i], fields[i + 1], fields[i + 2]];
    if (p.length === 0) {
      continue;
    }
    const row = seen.get(p) ?? new Map<string, string>();
    row.set(attr, value);
    seen.set(p, row);
  }

  for (const p of paths) {
    const row = seen.get(p);
    const text = row?.get("text");
    if (text === "unset") {
      continue;
    }
    const specified = (name: string): boolean => {
      const v = row?.get(name);
      return v !== undefined && v !== "unspecified" && v !== "unset";
    };
    if (specified("filter") || specified("ident") || specified("eol") || specified("text") || conversionConfigured) {
      affected.add(p);
    }
  }
  return affected;
}

/**
 * Read blob content by sha from the user's git store.
 */
export function catBlob(sha: string, cwd: string): Buffer {
  if (CONCRETE_OBJECT_ID.test(sha)) {
    try {
      const obj = readLoose(mainGitDir(cwd), sha.toLowerCase());
      if (obj?.type === "blob") {
        return obj.body;
      }
    } catch {
      // Fall through to git for packed objects.
    }
  }
  const r = gitBuf(["cat-file", "blob", sha], { cwd });
  if (r.status !== 0) {
    throw new Error(`git cat-file failed for ${sha}: ${r.stderr}`);
  }
  return r.stdout;
}

export type BlobObjectValidation =
  | { status: "blob" }
  | { status: "missing" }
  | { status: "non-blob"; type: string }
  | { status: "invalid-id" }
  | { status: "unreadable" };

/**
 * Validate many object ids with one `git cat-file --batch-check` spawn.
 * Object ids are deduplicated before they reach git, while the result map
 * retains the caller's ids so each restore path can keep its own error.
 */
export function validateBlobObjectsBatch(objectIds: string[], cwd: string): Map<string, BlobObjectValidation> {
  const result = new Map<string, BlobObjectValidation>();
  const unique: string[] = [];
  const seen = new Set<string>();

  for (const objectId of objectIds) {
    if (!/^[0-9a-f]{40}$/.test(objectId) && !/^[0-9a-f]{64}$/.test(objectId)) {
      result.set(objectId, { status: "invalid-id" });
      continue;
    }
    if (!seen.has(objectId)) {
      seen.add(objectId);
      unique.push(objectId);
    }
  }

  if (unique.length === 0) {
    return result;
  }

  const checked = git(["cat-file", "--batch-check"], { cwd, stdin: `${unique.join("\n")}\n` });
  if (checked.status !== 0) {
    for (const objectId of unique) {
      result.set(objectId, { status: "unreadable" });
    }
    return result;
  }

  const lines = checked.stdout.split(/\r?\n/);
  for (let i = 0; i < unique.length; i += 1) {
    const objectId = unique[i];
    const line = lines[i] ?? "";
    if (line === `${objectId} missing`) {
      result.set(objectId, { status: "missing" });
      continue;
    }
    const match = line.match(/^[0-9a-f]{40,64} (\S+) \d+$/);
    if (!match) {
      result.set(objectId, { status: "unreadable" });
      continue;
    }
    const type = match[1];
    result.set(objectId, type === "blob" ? { status: "blob" } : { status: "non-blob", type });
  }
  return result;
}

/** Blob size in bytes via `cat-file -s`. Never loads content. */
export function blobSize(sha: string, cwd: string): number {
  if (CONCRETE_OBJECT_ID.test(sha)) {
    try {
      const obj = readLoose(mainGitDir(cwd), sha.toLowerCase());
      if (obj?.type === "blob") {
        return obj.body.length;
      }
    } catch {
      // Fall through to git for packed objects.
    }
  }
  const r = git(["cat-file", "-s", sha], { cwd });
  if (r.status !== 0) {
    throw new Error(`git cat-file -s failed for ${sha}: ${r.stderr}`);
  }
  const size = Number.parseInt(r.stdout.trim(), 10);
  if (!Number.isFinite(size) || size < 0) {
    throw new Error(`git cat-file -s returned a non-size for ${sha}: ${r.stdout.trim()}`);
  }
  return size;
}

/**
 * Blob content in the working-tree form git would write when checking the blob
 * out to repoRelPath: the per-path smudge filter plus eol/autocrlf conversion
 * are applied, exactly as `git checkout` does. Use this instead of catBlob when
 * materializing worktree bytes so a soda-written file is byte-identical to a
 * native checkout on repos that use autocrlf, LFS, or a custom smudge filter.
 * The blob must already exist in the object store.
 */
export function catFileFiltered(sha: string, repoRelPath: string, cwd: string): Buffer {
  assertRepoRelativePath(repoRelPath);
  const viaFs = catFileFilteredViaFs(sha, repoRelPath, cwd);
  if (viaFs !== null) {
    return viaFs;
  }
  const r = gitBuf(["cat-file", "--filters", `--path=${repoRelPath}`, sha], { cwd });
  if (r.status !== 0) {
    throw new Error(`git cat-file --filters failed for ${repoRelPath}@${sha}: ${r.stderr}`);
  }
  return r.stdout;
}

/**
 * Smudge a loose blob for checkout form when only global autocrlf applies.
 * Custom filters / attributes / packed-only graphs fall through to git.
 * Gate is canInProcessAutocrlfClean only (checks no attribute files). Do not
 * use worktreeBlobHashIsRaw here: that ignores attributes and would skip a
 * custom smudge driver under autocrlf=false.
 * repoRelPath is accepted for parity with git's --path= filter selection; the
 * in-process path has no attribute drivers so the path only validates shape.
 */
function catFileFilteredViaFs(sha: string, repoRelPath: string, cwd: string): Buffer | null {
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  let gitDir: string;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return null;
  }
  // Simple text/eol attributes only. filter=/ident or complex patterns fall through.
  const attrEol = simpleTextEolAttrs(cwd, gitDir, repoRelPath);
  if (attrEol === "unsupported") {
    return null;
  }
  if (attrEol === null) {
    // No attribute files (or no match): global autocrlf path only.
    if (!canInProcessAutocrlfClean(cwd)) {
      return null;
    }
  }
  const obj = readLoose(gitDir, sha.toLowerCase());
  if (!obj || obj.type !== "blob") {
    return null;
  }
  if (attrEol) {
    if (attrEol.text === false) {
      return obj.body;
    }
    if (attrEol.eol === "crlf") {
      return autocrlfSmudgeBytes(obj.body);
    }
    if (attrEol.eol === "lf") {
      return obj.body;
    }
    // text set without eol: honor autocrlf for smudge.
  }
  const autocrlf = (bootstrapConfigEntry(cwd, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  if (autocrlf === "true") {
    return autocrlfSmudgeBytes(obj.body);
  }
  // input: smudge is identity (clean still normalizes CRLF on write).
  if (autocrlf === "input") {
    return obj.body;
  }
  // Explicit text+eol already handled; bare text with autocrlf off is identity.
  if (attrEol?.text) {
    return obj.body;
  }
  return null;
}

/**
 * Read root .gitattributes + info/attributes for a single path when only text/eol
 * matter. Returns null when no attribute files exist. Returns "unsupported" when
 * a filter/ident driver or non-literal pattern appears so callers use git.
 */
function simpleTextEolAttrs(
  cwd: string,
  gitDir: string,
  repoRelPath: string,
): { text?: boolean; eol?: string } | null | "unsupported" {
  const files = [path.join(cwd, ".gitattributes"), path.join(gitDir, "info", "attributes")];
  const existing = files.filter((f) => fs.existsSync(f));
  if (existing.length === 0) {
    return null;
  }
  let text: boolean | undefined;
  let eol: string | undefined;
  for (const file of existing) {
    let raw: string;
    try {
      raw = fs.readFileSync(file, "utf8");
    } catch {
      return "unsupported";
    }
    for (const lineRaw of raw.split(/\r?\n/)) {
      const line = lineRaw.replace(/#.*$/, "").trim();
      if (!line) {
        continue;
      }
      const parts = line.split(/\s+/);
      const pattern = parts[0]!;
      let lineText: boolean | undefined;
      let lineEol: string | undefined;
      let byteAffecting = false;
      for (let i = 1; i < parts.length; i += 1) {
        const a = parts[i]!;
        // diff/merge only change presentation; status/smudge ignore them.
        if (
          a === "diff" ||
          a === "-diff" ||
          a.startsWith("diff=") ||
          a === "merge" ||
          a === "-merge" ||
          a.startsWith("merge=")
        ) {
          continue;
        }
        if (a.startsWith("filter") || a === "ident" || a === "-ident") {
          return "unsupported";
        }
        if (a === "text" || a === "text=auto") {
          byteAffecting = true;
          lineText = true;
        } else if (a === "-text") {
          byteAffecting = true;
          lineText = false;
        } else if (a.startsWith("eol=")) {
          byteAffecting = true;
          lineEol = a.slice(4).toLowerCase();
          if (lineEol !== "crlf" && lineEol !== "lf" && lineEol !== "native") {
            return "unsupported";
          }
        } else if (a === "binary") {
          byteAffecting = true;
          lineText = false;
        } else {
          // Unknown attribute that may rewrite bytes: do not guess.
          return "unsupported";
        }
      }
      if (!byteAffecting) {
        // Presentation-only line (e.g. `*.py diff=python`): ignore for FS.
        continue;
      }
      // Only exact-path and * patterns for byte-affecting rules; globs need git.
      if (pattern !== "*" && pattern !== repoRelPath) {
        if (/[*?[\]\\]/.test(pattern) || pattern.startsWith(":") || pattern.includes("/")) {
          return "unsupported";
        }
        continue;
      }
      if (lineText !== undefined) {
        text = lineText;
      }
      if (lineEol !== undefined) {
        eol = lineEol;
      }
    }
  }
  return { text, eol };
}

/**
 * Uncapped async twin of catFileFiltered; callers materializing a blob that may
 * exceed the synchronous git buffer cap must use it.
 */
export async function catFileFilteredAsync(sha: string, repoRelPath: string, cwd: string): Promise<Buffer> {
  assertRepoRelativePath(repoRelPath);
  const viaFs = catFileFilteredViaFs(sha, repoRelPath, cwd);
  if (viaFs !== null) {
    return viaFs;
  }
  const r = await gitBufAsync(["cat-file", "--filters", `--path=${repoRelPath}`, sha], { cwd });
  if (r.status !== 0) {
    throw new Error(`git cat-file --filters failed for ${repoRelPath}@${sha}: ${r.stderr}`);
  }
  return r.stdout;
}

async function readValidatedFilteredFallback(
  entry: { oid: string; path: string },
  cwd: string,
): Promise<Buffer> {
  const result = await gitBufAsync(["cat-file", "-t", entry.oid], { cwd });
  if (result.status !== 0) {
    throw new Error(`git cat-file -t failed for ${entry.oid} at ${entry.path}: ${result.stderr}`);
  }
  const type = result.stdout.toString("utf8").trim();
  if (type !== "blob") {
    throw new Error(`git cat-file --filters returned non-blob object ${entry.oid} for ${entry.path}: ${type}`);
  }
  return catFileFilteredAsync(entry.oid, entry.path, cwd);
}

/**
 * Stream checkout-form blobs for path-specific requests. The batch protocol is
 * size-framed, but Git reports stored size even under `--filters`; stream only
 * when attributes and config prove identity output. Paths that cannot be
 * represented safely use the validated per-file reader instead.
 */
export async function forEachFilteredBlob(
  entries: readonly { oid: string; path: string }[],
  cwd: string,
  consume: (entry: { oid: string; path: string }, bytes: Buffer) => void,
): Promise<void> {
  if (entries.length === 0) {
    return;
  }
  const backend = requireGitBackend();
  for (const entry of entries) {
    assertRepoRelativePath(entry.path);
    if (!CONCRETE_OBJECT_ID.test(entry.oid)) {
      throw new Error(`invalid git object id for ${entry.path}: ${entry.oid}`);
    }
  }

  const usePerFile = backend.hasRepo?.(cwd) === true;
  if (usePerFile) {
    for (const entry of entries) {
      consume(entry, await readValidatedFilteredFallback(entry, cwd));
    }
    return;
  }

  let group: Array<{ oid: string; path: string }> = [];
  const flush = async (): Promise<void> => {
    if (group.length === 0) {
      return;
    }
    const current = group;
    group = [];
    const identity = nativeFilteredGroupIdentity(current, cwd);
    if (identity === null) {
      for (const entry of current) {
        consume(entry, await readValidatedFilteredFallback(entry, cwd));
      }
      return;
    }
    let index = 0;
    while (index < current.length) {
      if (!identity[index]) {
        const entry = current[index]!;
        consume(entry, await readValidatedFilteredFallback(entry, cwd));
        index += 1;
        continue;
      }
      let end = index + 1;
      while (end < current.length && identity[end]) {
        end += 1;
      }
      await streamFilteredBlobGroup(current.slice(index, end), cwd, consume);
      index = end;
    }
  };

  for (const entry of entries) {
    if (
      isGitAttributesPath(entry.path) ||
      entry.path.includes("\n") ||
      entry.path.includes("\r") ||
      /^\s/.test(entry.path)
    ) {
      await flush();
      consume(entry, await readValidatedFilteredFallback(entry, cwd));
      await flush();
    } else {
      group.push(entry);
    }
  }
  await flush();
}

const FILTER_IDENTITY_ATTRIBUTES = [
  "filter",
  "ident",
  "text",
  "eol",
  "working-tree-encoding",
  "crlf",
] as const;
const FILTER_IDENTITY_ATTRIBUTE_SET = new Set<string>(FILTER_IDENTITY_ATTRIBUTES);

/** Match the .gitattributes basename without assuming a separator style. */
export function isGitAttributesPath(repoRelPath: string): boolean {
  const basename = repoRelPath.split(/[\\/]/).at(-1);
  return basename?.toLowerCase() === ".gitattributes";
}

/**
 * Return per-request eligibility for the size-framed filtered batch protocol.
 * Null means the metadata could not be trusted and every request must use the
 * validated singular reader.
 */
function nativeFilteredGroupIdentity(
  entries: readonly { oid: string; path: string }[],
  cwd: string,
): boolean[] | null {
  const paths = [...new Set(entries.map((entry) => entry.path))];
  try {
    const result = git(
      ["check-attr", "-z", "--stdin", ...FILTER_IDENTITY_ATTRIBUTES],
      { cwd, stdin: Buffer.from(paths.map((repoRelPath) => `${repoRelPath}\0`).join(""), "utf8") },
    );
    if (result.status !== 0) {
      return null;
    }

    const fields = result.stdout.split("\0");
    if (fields.pop() !== "" || fields.length !== paths.length * FILTER_IDENTITY_ATTRIBUTES.length * 3) {
      return null;
    }
    const attributesByPath = new Map<string, Map<string, string>>(
      paths.map((repoRelPath) => [repoRelPath, new Map<string, string>()]),
    );
    for (let index = 0; index < fields.length; index += 3) {
      const repoRelPath = fields[index]!;
      const attribute = fields[index + 1]!;
      const value = fields[index + 2]!;
      const pathAttributes = attributesByPath.get(repoRelPath);
      if (
        !pathAttributes ||
        !FILTER_IDENTITY_ATTRIBUTE_SET.has(attribute) ||
        pathAttributes.has(attribute)
      ) {
        return null;
      }
      pathAttributes.set(attribute, value);
    }
    for (const pathAttributes of attributesByPath.values()) {
      if (pathAttributes.size !== FILTER_IDENTITY_ATTRIBUTES.length) {
        return null;
      }
    }

    const unsetOrUnspecified = (value: string): boolean => value === "unset" || value === "unspecified";
    let autocrlfIsIdentity: boolean | null = null;
    return entries.map((entry) => {
      const attributes = attributesByPath.get(entry.path);
      if (!attributes) {
        return false;
      }
      const filter = attributes.get("filter")!;
      const ident = attributes.get("ident")!;
      const encoding = attributes.get("working-tree-encoding")!;
      if (![filter, ident, encoding].every(unsetOrUnspecified)) {
        return false;
      }

      const text = attributes.get("text")!;
      const eol = attributes.get("eol")!;
      const crlf = attributes.get("crlf")!;
      if (text === "unset" || eol === "lf") {
        return true;
      }
      if (![text, eol, crlf].every(unsetOrUnspecified)) {
        return false;
      }

      if (autocrlfIsIdentity === null) {
        const config = bootstrapConfigEntry(cwd, "core.autocrlf");
        autocrlfIsIdentity =
          config === null || /^(?:false|no|off|0|input)$/i.test(config.value.trim());
      }
      return autocrlfIsIdentity;
    });
  } catch {
    return null;
  }
}

async function streamFilteredBlobGroup(
  entries: readonly { oid: string; path: string }[],
  cwd: string,
  consume: (entry: { oid: string; path: string }, bytes: Buffer) => void,
): Promise<void> {
  let recordIndex = 0;
  let state: "header" | "body" | "trailer" = "header";
  let headerParts: Buffer[] = [];
  let headerBytes = 0;
  let bodyParts: Buffer[] = [];
  let bodyBytes = 0;
  let bodySize = 0;

  const processChunk = (chunk: Buffer): void => {
    let offset = 0;
    while (offset < chunk.length) {
      if (recordIndex >= entries.length) {
        throw new Error("git cat-file --batch --filters returned trailing bytes after the final record");
      }
      const entry = entries[recordIndex]!;
      if (state === "header") {
        const newline = chunk.indexOf(0x0a, offset);
        if (newline < 0) {
          const fragment = chunk.subarray(offset);
          if (fragment.length > 0) {
            headerParts.push(fragment);
            headerBytes += fragment.length;
          }
          return;
        }
        if (newline > offset) {
          const fragment = chunk.subarray(offset, newline);
          headerParts.push(fragment);
          headerBytes += fragment.length;
        }
        const header = Buffer.concat(headerParts, headerBytes).toString("utf8");
        headerParts = [];
        headerBytes = 0;
        offset = newline + 1;

        const match = header.match(/^([0-9a-f]{40,64}) (\S+) (\d+)$/);
        if (!match) {
          throw new Error(`invalid git cat-file --batch --filters header for ${entry.path}: ${header}`);
        }
        const [, oid, type, sizeText] = match;
        if (oid !== entry.oid) {
          throw new Error(
            `git cat-file --batch --filters returned oid ${oid} for ${entry.path}, expected ${entry.oid}`,
          );
        }
        if (type !== "blob") {
          throw new Error(
            `git cat-file --batch --filters returned non-blob object ${oid} for ${entry.path}: ${type}`,
          );
        }
        bodySize = Number(sizeText);
        if (!Number.isSafeInteger(bodySize) || bodySize < 0) {
          throw new Error(`invalid git cat-file --batch --filters size for ${entry.path}: ${sizeText}`);
        }
        bodyParts = [];
        bodyBytes = 0;
        state = bodySize === 0 ? "trailer" : "body";
        continue;
      }

      if (state === "body") {
        const take = Math.min(bodySize - bodyBytes, chunk.length - offset);
        if (take > 0) {
          bodyParts.push(chunk.subarray(offset, offset + take));
          bodyBytes += take;
          offset += take;
        }
        if (bodyBytes === bodySize) {
          state = "trailer";
        }
        continue;
      }

      if (chunk[offset] !== 0x0a) {
        throw new Error(`invalid git cat-file --batch --filters record newline for ${entry.path}`);
      }
      offset += 1;
      const bytes = Buffer.concat(bodyParts, bodySize);
      bodyParts = [];
      bodyBytes = 0;
      bodySize = 0;
      state = "header";
      recordIndex += 1;
      consume(entry, bytes);
    }
  };
  const parserState = (): string => state;

  const request = Buffer.from(entries.map((entry) => `${entry.oid} ${entry.path}\n`).join(""), "utf8");
  const result = await runGitStreamAsync(["cat-file", "--batch", "--filters"], { cwd, stdin: request }, processChunk);
  if (result.status !== 0) {
    throw new Error(`git cat-file --batch --filters failed: ${result.stderr}`);
  }
  if (parserState() === "body") {
    throw new Error(`truncated git cat-file --batch --filters body for ${entries[recordIndex]!.path}`);
  }
  if (parserState() === "trailer") {
    throw new Error(`missing git cat-file --batch --filters record newline for ${entries[recordIndex]!.path}`);
  }
  if (headerBytes > 0) {
    throw new Error(`truncated git cat-file --batch --filters header for ${entries[recordIndex]!.path}`);
  }
  if (recordIndex !== entries.length) {
    throw new Error(
      `git cat-file --batch --filters returned ${recordIndex} of ${entries.length} records`,
    );
  }
}

/**
 * Resolve a ref (any rev-parse expression) to a SHA. Returns null on failure.
 *
 * Fast path: plain `HEAD` and fully-qualified `refs/...` names on real-disk
 * repos resolve via fs (see git/head.ts) so status/reconcile/push do not pay a
 * git spawn per tip read. MemoryPal-owned repos skip the fs path and keep the
 * backend spawn. Complex expressions (peels, upstreams, short names) still
 * shell `git rev-parse`.
 */
export function revParse(rev: string, cwd: string): string | null {
  const backend = requireGitBackend();
  // MemoryPal owns in-memory refs; do not read the host .git tree for those.
  if (backend.hasRepo?.(cwd) !== true) {
    if (rev === "HEAD") {
      try {
        const { sha } = readHeadDirect(cwd);
        if (sha) {
          return sha;
        }
      } catch {
        // Missing/unborn .git: fall through to git for identical null/error.
      }
    } else if (rev === "FETCH_HEAD") {
      try {
        const sha = readFetchHeadSha(cwd);
        if (sha) {
          return sha;
        }
      } catch {
        // Fall through when FETCH_HEAD is missing or malformed.
      }
    } else if (rev.startsWith("refs/")) {
      try {
        const sha = resolveRefViaFs(cwd, rev);
        if (sha) {
          return sha;
        }
      } catch {
        // Fall through when the gitdir layout is unreadable.
      }
    }
  }
  const r = git(["rev-parse", rev], { cwd });
  if (r.status !== 0) {
    return null;
  }
  return r.stdout.trim();
}

/** First line of FETCH_HEAD is `<sha>\\t...` after a successful fetch. */
function readFetchHeadSha(cwd: string): string | null {
  const file = path.join(mainGitDir(cwd), "FETCH_HEAD");
  if (!fs.existsSync(file)) {
    return null;
  }
  const first = fs.readFileSync(file, "utf8").split(/\r?\n/, 1)[0] ?? "";
  const sha = first.split(/\s/, 1)[0] ?? "";
  return CONCRETE_OBJECT_ID.test(sha) ? sha : null;
}

/**
 * Resolve any git rev expression to a full commit sha, or null when it does
 * not name an existing commit. Unlike revParse, this peels to a commit and
 * verifies existence, so a non-null result is a valid submitted-changelist
 * identity. Accepts a full sha, any unambiguous short sha, a branch, a tag,
 * or expressions like HEAD~3. Callers must never persist or print a short
 * sha; resolve to the full sha returned here and use that.
 *
 * Fast path: HEAD and refs/{heads,remotes,sd}/... already name commits, so
 * peels are identity after revParse's fs path.
 */
export function resolveCommit(rev: string, cwd: string): string | null {
  if (
    rev === "HEAD" ||
    rev === "FETCH_HEAD" ||
    rev.startsWith("refs/heads/") ||
    rev.startsWith("refs/remotes/") ||
    rev.startsWith("refs/sd/")
  ) {
    return revParse(rev, cwd);
  }
  // Full object id: read the loose commit header instead of peeling via git.
  if (CONCRETE_OBJECT_ID.test(rev) && requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const obj = readLoose(mainGitDir(cwd), rev.toLowerCase());
      if (obj?.type === "commit") {
        return rev.toLowerCase();
      }
      if (obj) {
        return null;
      }
    } catch {
      // Fall through to git for packed objects.
    }
  }
  const r = git(["rev-parse", "--verify", "--quiet", `${rev}^{commit}`], { cwd });
  if (r.status !== 0) {
    return null;
  }
  const sha = r.stdout.trim();
  return sha || null;
}

/**
 * Return the OID of the file at depot path under the given commit. Uses
 * `git ls-tree -r <ref> -- <path>` which is one cheap spawn.
 */
export function lookupBlobAt(ref: string, repoRelPath: string, cwd: string): string | null {
  // Loose commit tree: one path lookup without ls-tree. Resolve HEAD/refs via the
  // existing revParse fs path first so materialize/shelf/print skip the spawn.
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const sha =
        CONCRETE_OBJECT_ID.test(ref) ? ref.toLowerCase() : revParse(ref, cwd);
      if (sha && CONCRETE_OBJECT_ID.test(sha)) {
        const blobs = listCommitBlobPaths(mainGitDir(cwd), sha);
        if (blobs) {
          return blobs.get(repoRelPath) ?? null;
        }
      }
    } catch {
      // Fall through to git for packed objects and exotic layouts.
    }
  }
  const r = git(["ls-tree", "-r", ref, "--", repoRelPath], { cwd });
  if (r.status !== 0) {
    return null;
  }
  const line = r.stdout.trim().split("\n")[0];
  if (!line) {
    return null;
  }
  const m = line.match(/^\d+\s+blob\s+([0-9a-f]{40,64})\s+/);
  return m ? m[1] : null;
}

// Per-process, per-repo memo of resolved `<commit>:<path>` blob lookups.
// Self-heal and auto-discovery both resolve HEAD blobs for overlapping path
// sets inside a single invocation, which cost two identical
// `cat-file --batch-check` spawns.
//
// INVARIANT: only a concrete object id may be memoized. A commit's tree is
// immutable, so a resolved oid can never go stale, and that is the only reason
// this is safe to keep for the life of the process. A symbolic ref such as
// "HEAD" names different trees over time and must always re-resolve.
const blobLookupMemo = new Map<string, Map<string, string | null>>();
const CONCRETE_OBJECT_ID = /^[0-9a-f]{40,64}$/;

/**
 * Batched form of `lookupBlobAt`. Resolves many `<ref>:<path>` lookups in a
 * single `git cat-file --batch-check` spawn. Returns a map from input path
 * to blob OID, or null when the path is not a blob at that ref (missing, or
 * a tree). De-duplicates input. Returns an empty map when paths is empty.
 *
 * Hot path: auto-discovery calls this once per command with every path that
 * git status flagged. Avoids the previous O(N) `ls-tree` spawn-per-file cost
 * that made `sd opened` measurably slow on dirty workspaces.
 *
 * Paths containing newline bytes are silently dropped because the
 * `cat-file --batch-check` protocol is line-delimited.
 */
export function lookupBlobsAtBatch(
  ref: string,
  paths: string[],
  cwd: string,
): Map<string, string | null> {
  const out = new Map<string, string | null>();
  if (paths.length === 0) {
    return out;
  }
  // Resolve symbolic tips (HEAD, refs/...) once so the loose-tree path and the
  // concrete-oid memo apply. Revert/shelf always pass "HEAD"; without this peel
  // every restore paid a cat-file --batch-check spawn.
  let concreteRef = ref;
  if (!CONCRETE_OBJECT_ID.test(ref) && requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const peeled = revParse(ref, cwd);
      if (peeled && CONCRETE_OBJECT_ID.test(peeled)) {
        concreteRef = peeled.toLowerCase();
      }
    } catch {
      // Keep the caller's ref for the git fallthrough.
    }
  }
  const memo = CONCRETE_OBJECT_ID.test(concreteRef) ? getBlobMemo(cwd, concreteRef) : undefined;
  const unique: string[] = [];
  const seen = new Set<string>();
  for (const p of paths) {
    if (p.includes("\n") || p.includes("\r")) {
      continue;
    }
    if (seen.has(p)) {
      continue;
    }
    seen.add(p);
    const remembered = memo?.get(p);
    if (remembered !== undefined) {
      out.set(p, remembered);
      continue;
    }
    unique.push(p);
  }
  if (unique.length === 0) {
    return out;
  }
  // Loose commit tree: resolve path→blob without cat-file --batch-check.
  if (CONCRETE_OBJECT_ID.test(concreteRef) && requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const blobs = listCommitBlobPaths(mainGitDir(cwd), concreteRef);
      if (blobs) {
        for (const p of unique) {
          const oid = blobs.has(p) ? blobs.get(p)! : null;
          out.set(p, oid);
          memo?.set(p, oid);
        }
        return out;
      }
    } catch {
      // Fall through to git.
    }
  }
  // Prefer the original ref in the batch protocol so git still peels tags/etc.
  const stdin = unique.map((p) => `${ref}:${p}`).join("\n") + "\n";
  const r = git(["cat-file", "--batch-check"], { cwd, stdin });
  if (r.status !== 0) {
    // A failed spawn says nothing about the tree, so its nulls are not
    // memoized; a later call must be free to ask again.
    for (const p of unique) {
      out.set(p, null);
    }
    return out;
  }
  const lines = r.stdout.split("\n");
  for (let i = 0; i < unique.length; i += 1) {
    const line = lines[i] ?? "";
    const m = line.match(/^([0-9a-f]{40,64}) blob\b/);
    const oid = m ? m[1] : null;
    out.set(unique[i], oid);
    memo?.set(unique[i], oid);
  }
  return out;
}

function getBlobMemo(cwd: string, ref: string): Map<string, string | null> {
  const key = `${cwd}\u0000${ref}`;
  const existing = blobLookupMemo.get(key);
  if (existing) {
    return existing;
  }
  const created = new Map<string, string | null>();
  blobLookupMemo.set(key, created);
  return created;
}

// Windows caps a spawned command line near 32767 bytes. Batched
// `git ls-tree -r -z <ref> -- <paths>` puts every pathspec on argv, so a very
// large submit would overflow that limit in a single call. Budget the pathspec
// bytes well under the cap and leave headroom for the git program path, the
// trusted -c config prefix, and the fixed ls-tree flags.
export const LS_TREE_ARGV_BUDGET_BYTES = 30000;

// Split a pathspec list into batches whose joined argv stays within a byte
// budget. A path that alone exceeds the budget still goes out in its own batch:
// git accepts one long pathspec, and dropping a path would silently corrupt the
// read. Input order is preserved so callers that map results by path are
// unaffected by where the batch boundaries fall.
export function chunkPathspecsByArgvBudget(paths: string[], budgetBytes: number): string[][] {
  const chunks: string[][] = [];
  let current: string[] = [];
  let currentBytes = 0;
  for (const p of paths) {
    // The +1 approximates the single-byte argv separator between pathspecs.
    const cost = Buffer.byteLength(p, "utf8") + 1;
    if (current.length > 0 && currentBytes + cost > budgetBytes) {
      chunks.push(current);
      current = [];
      currentBytes = 0;
    }
    current.push(p);
    currentBytes += cost;
  }
  if (current.length > 0) {
    chunks.push(current);
  }
  return chunks;
}

// Read `git ls-tree -r -z <ref> -- <paths>` in argv-bounded batches and merge
// the NUL-delimited stdout. One batch is the common case; a submit large enough
// to overflow the command line fans out into several bounded spawns. Any batch
// failure is returned as-is so callers keep their own fail-loud handling.
export function lsTreeInfoZBatched(
  ref: string,
  paths: string[],
  cwd: string,
  budgetBytes: number = LS_TREE_ARGV_BUDGET_BYTES,
): GitResult {
  if (paths.length > 0 && requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const sha = CONCRETE_OBJECT_ID.test(ref) ? ref.toLowerCase() : revParse(ref, cwd);
      if (sha && CONCRETE_OBJECT_ID.test(sha)) {
        const meta = listCommitBlobMeta(mainGitDir(cwd), sha);
        if (meta) {
          const parts: string[] = [];
          for (const p of paths) {
            const ent = meta.get(p);
            if (!ent) {
              continue;
            }
            // git ls-tree -z: `<mode> blob <oid>\\t<path>\\0`
            parts.push(`${ent.mode} blob ${ent.oid}\t${p}`);
          }
          return { status: 0, stdout: parts.length > 0 ? `${parts.join("\0")}\0` : "", stderr: "" };
        }
      }
    } catch {
      // Fall through to git.
    }
  }
  let combined = "";
  for (const chunk of chunkPathspecsByArgvBudget(paths, budgetBytes)) {
    const r = git(["ls-tree", "-r", "-z", ref, "--", ...chunk], { cwd });
    if (r.status !== 0) {
      return r;
    }
    combined += r.stdout;
  }
  return { status: 0, stdout: combined, stderr: "" };
}

export const READ_BLOBS_BATCH_BUDGET_BYTES = 256 * 1024 * 1024;

export async function readBlobsAtBatch(
  ref: string,
  paths: string[],
  cwd: string,
  maxBatchBytes: number = READ_BLOBS_BATCH_BUDGET_BYTES,
): Promise<Map<string, Buffer | null>> {
  const out = new Map<string, Buffer | null>();
  if (paths.length === 0) {
    return out;
  }

  for (const p of paths) {
    out.set(p, null);
  }

  const unique: string[] = [];
  const seen = new Set<string>();
  for (const p of paths) {
    if (p.includes("\n") || p.includes("\r")) {
      continue;
    }
    if (seen.has(p)) {
      continue;
    }
    seen.add(p);
    unique.push(p);
  }

  if (unique.length === 0) {
    return out;
  }

  const lsTree = lsTreeInfoZBatched(ref, unique, cwd);
  if (lsTree.status !== 0) {
    return out;
  }

  const pathToOid = new Map<string, string>();
  const entries = lsTree.stdout.split("\0");
  for (const entry of entries) {
    if (!entry) {
      continue;
    }
    const tab = entry.indexOf("\t");
    if (tab < 0) {
      continue;
    }
    const meta = entry.slice(0, tab);
    const repoRel = entry.slice(tab + 1);
    const m = meta.match(/^\d+\s+blob\s+([0-9a-f]{40,64})$/);
    if (!m) {
      continue;
    }
    pathToOid.set(repoRel, m[1]);
  }

  const oids: Array<{ oid: string; path: string }> = [];
  for (const p of unique) {
    const oid = pathToOid.get(p);
    if (!oid) {
      continue;
    }
    oids.push({ oid, path: p });
  }

  if (oids.length === 0) {
    return out;
  }

  // Loose blobs: fill without cat-file --batch when every oid is unpacked.
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const gitDir = mainGitDir(cwd);
      let allLoose = true;
      for (const { oid, path: repoRel } of oids) {
        const obj = readLoose(gitDir, oid.toLowerCase());
        if (!obj || obj.type !== "blob") {
          allLoose = false;
          break;
        }
        out.set(repoRel, obj.body);
      }
      if (allLoose) {
        return out;
      }
      for (const p of unique) {
        out.set(p, null);
      }
    } catch {
      for (const p of unique) {
        out.set(p, null);
      }
    }
  }

  // A single git cat-file --batch emits every requested blob concatenated on
  // stdout, and the async git backend collects that stdout into one Buffer.
  // Node throws ERR_BUFFER_TOO_LARGE once a single Buffer nears its 2GiB cap,
  // so an unbounded batch over a large changelist would crash the read the same
  // way the sync path overflowed its 256MiB spawn cap. Split the reads so no
  // one batch requests more than maxBatchBytes of blob content. A blob larger
  // than the budget still reads in its own batch: git accepts it, and skipping
  // it would silently drop committed content from the diff. The returned Map
  // still holds every blob at once, so peak memory stays bounded by the sum of
  // the read blobs, which is inherent to this batched-read contract.
  const uniqueOids = [...new Set(oids.map((entry) => entry.oid))];
  const sizeByOid = await blobSizesForOids(uniqueOids, cwd);
  const groups = chunkBlobReadsBySizeBudget(oids, (entry) => sizeByOid.get(entry.oid) ?? 0, maxBatchBytes);
  for (const group of groups) {
    const batch = await gitBufAsync(["cat-file", "--batch"], { cwd, stdin: `${group.map(({ oid }) => oid).join("\n")}\n` });
    if (batch.status !== 0) {
      return out;
    }
    parseCatFileBatchInto(batch.stdout ?? Buffer.alloc(0), group, out);
  }

  return out;
}

// Resolve blob sizes for a set of OIDs in one cat-file --batch-check spawn. Its
// stdout is one short metadata line per OID, never blob content, so it stays
// tiny regardless of blob size. An OID with no parsed size maps to nothing and
// the caller treats it as zero, so it still groups.
async function blobSizesForOids(oids: string[], cwd: string): Promise<Map<string, number>> {
  const sizes = new Map<string, number>();
  if (oids.length === 0) {
    return sizes;
  }
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const gitDir = mainGitDir(cwd);
      let allLoose = true;
      for (const oid of oids) {
        if (!CONCRETE_OBJECT_ID.test(oid)) {
          allLoose = false;
          break;
        }
        const obj = readLoose(gitDir, oid.toLowerCase());
        if (!obj || obj.type !== "blob") {
          allLoose = false;
          break;
        }
        sizes.set(oid, obj.body.length);
      }
      if (allLoose) {
        return sizes;
      }
      sizes.clear();
    } catch {
      sizes.clear();
    }
  }
  const r = await gitAsync(["cat-file", "--batch-check"], { cwd, stdin: `${oids.join("\n")}\n` });
  if (r.status !== 0) {
    return sizes;
  }
  for (const line of r.stdout.split("\n")) {
    const m = line.match(/^([0-9a-f]{40,64}) blob (\d+)$/);
    if (m) {
      sizes.set(m[1], Number.parseInt(m[2], 10));
    }
  }
  return sizes;
}

// Split blob-read entries into batches whose combined content stays within a
// byte budget, so no single cat-file --batch produces more stdout than fits in
// one Buffer. An entry whose own size exceeds the budget is emitted as a solo
// batch rather than dropped. Input order is preserved so each batch's stdout
// stays aligned with the entries fed to it.
export function chunkBlobReadsBySizeBudget<T>(entries: T[], sizeOf: (entry: T) => number, budgetBytes: number): T[][] {
  const chunks: T[][] = [];
  let current: T[] = [];
  let currentBytes = 0;
  for (const entry of entries) {
    const size = sizeOf(entry);
    if (current.length > 0 && currentBytes + size > budgetBytes) {
      chunks.push(current);
      current = [];
      currentBytes = 0;
    }
    current.push(entry);
    currentBytes += size;
  }
  if (current.length > 0) {
    chunks.push(current);
  }
  return chunks;
}

// Parse one cat-file --batch stdout into out, aligned to the entries that were
// fed to that batch. Each record is a `<oid> <type> <size>\n` header followed
// by <size> content bytes and a trailing newline. A missing or malformed record
// leaves the path null, matching the fail-loud contract of the read.
function parseCatFileBatchInto(stdout: Buffer, entries: Array<{ oid: string; path: string }>, out: Map<string, Buffer | null>): void {
  let offset = 0;
  for (const { path } of entries) {
    const headerEnd = stdout.indexOf(0x0a, offset);
    if (headerEnd < 0) {
      out.set(path, null);
      break;
    }

    const header = stdout.subarray(offset, headerEnd).toString("utf8");
    offset = headerEnd + 1;

    const missingMatch = header.match(/^([0-9a-f]{40,64}) missing$/);
    if (missingMatch) {
      out.set(path, null);
      continue;
    }

    const blobMatch = header.match(/^([0-9a-f]{40,64}) (\S+) (\d+)$/);
    if (!blobMatch) {
      out.set(path, null);
      continue;
    }

    const [, , type, sizeText] = blobMatch;
    const size = Number.parseInt(sizeText, 10);
    const contentStart = offset;
    const contentEnd = contentStart + size;
    if (contentEnd + 1 > stdout.length) {
      out.set(path, null);
      break;
    }

    if (type === "blob") {
      out.set(path, stdout.subarray(contentStart, contentEnd));
    } else {
      out.set(path, null);
    }
    offset = contentEnd + 1;
  }
}

/**
 * Read many blobs by sha through a size-budgeted `git cat-file --batch` contract.
 * Returns a map from input sha to bytes, or null when the object is missing or is
 * not a blob. De-duplicates input; returns an empty map for empty input (no spawn).
 *
 * Hot path: the tree-level merge engine needs every changed blob across base,
 * ours, and theirs. Reading them one `cat-file blob <sha>` spawn at a time costs
 * one subprocess per side per changed path on the reconcile path, so the helper
 * groups them into batches and uses a batch-check to size each blob before the
 * read. The budget exists so a single batch never exceeds the async stream size
 * cap while a blob larger than the budget still reads in its own batch.
 */
export async function catBlobsBatch(shas: string[], cwd: string): Promise<Map<string, Buffer | null>> {
  const out = new Map<string, Buffer | null>();
  if (shas.length === 0) {
    return out;
  }
  const unique: string[] = [];
  const seen = new Set<string>();
  for (const sha of shas) {
    if (seen.has(sha)) {
      continue;
    }
    seen.add(sha);
    unique.push(sha);
    out.set(sha, null);
  }
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const gitDir = mainGitDir(cwd);
      let allLoose = true;
      for (const sha of unique) {
        if (!CONCRETE_OBJECT_ID.test(sha)) {
          allLoose = false;
          break;
        }
        const obj = readLoose(gitDir, sha.toLowerCase());
        if (!obj || obj.type !== "blob") {
          allLoose = false;
          break;
        }
        out.set(sha, obj.body);
      }
      if (allLoose) {
        return out;
      }
      for (const sha of unique) {
        out.set(sha, null);
      }
    } catch {
      for (const sha of unique) {
        out.set(sha, null);
      }
    }
  }
  // Preserve the null-for-missing contract while keeping each batch under the size budget.
  const entries = unique.map((sha) => ({ oid: sha, path: sha }));
  const sizeByOid = await blobSizesForOids(unique, cwd);
  const groups = chunkBlobReadsBySizeBudget(entries, (entry) => sizeByOid.get(entry.oid) ?? 0, READ_BLOBS_BATCH_BUDGET_BYTES);
  for (const group of groups) {
    const batch = await gitBufAsync(["cat-file", "--batch"], { cwd, stdin: `${group.map(({ oid }) => oid).join("\n")}\n` });
    if (batch.status !== 0) {
      throw new Error(`git cat-file --batch failed: ${batch.stderr}`);
    }
    parseCatFileBatchInto(batch.stdout ?? Buffer.alloc(0), group, out);
  }
  return out;
}

/**
 * git rev-list <a>..<b> --count → number of commits b ahead of a.
 */
export function revListCount(from: string, to: string, cwd: string): number {
  const viaFs = revListCountViaLoose(from, to, cwd);
  if (viaFs !== undefined) {
    return viaFs;
  }
  const r = git(["rev-list", `${from}..${to}`, "--count"], { cwd });
  if (r.status !== 0) {
    return 0;
  }
  return parseInt(r.stdout.trim(), 10) || 0;
}

/**
 * Count commits reachable from `to` but not from `from` using loose objects.
 * Returns undefined when any needed object is packed/missing so callers fall
 * back to git. Fixture repos keep short loose histories, so this removes the
 * rev-list --count spawns on reconcile/status divergence paths.
 */
function revListCountViaLoose(from: string, to: string, cwd: string): number | undefined {
  if (!CONCRETE_OBJECT_ID.test(from) || !CONCRETE_OBJECT_ID.test(to)) {
    return undefined;
  }
  if (from === to) {
    return 0;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return undefined;
  }
  let gitDir: string;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return undefined;
  }
  const fromReachable = new Set<string>();
  const stack = [from];
  while (stack.length > 0) {
    const sha = stack.pop()!;
    if (fromReachable.has(sha)) {
      continue;
    }
    fromReachable.add(sha);
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return undefined;
    }
    for (const p of commitParentOids(obj.body)) {
      stack.push(p);
    }
  }
  let count = 0;
  const seen = new Set<string>();
  const q = [to];
  while (q.length > 0) {
    const sha = q.pop()!;
    if (seen.has(sha) || fromReachable.has(sha)) {
      continue;
    }
    seen.add(sha);
    count += 1;
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return undefined;
    }
    for (const p of commitParentOids(obj.body)) {
      q.push(p);
    }
  }
  return count;
}

/**
 * git rev-list <ref> --count → number of commits reachable from ref. Used to
 * report how far a branch is ahead of an upstream that does not exist yet,
 * where every local commit is unpublished.
 */
export function countCommits(ref: string, cwd: string): number {
  const r = git(["rev-list", ref, "--count"], { cwd });
  if (r.status !== 0) {
    return 0;
  }
  return parseInt(r.stdout.trim(), 10) || 0;
}

/**
 * Determine if `ancestor` is an ancestor of `descendant`.
 *
 * Full SHAs are immutable identities, so a process-local memo keyed by
 * main-gitdir + pair collapses repeated divergence/reconcile checks that
 * re-ask the same ancestry during one command.
 */
const isAncestorMemo = new Map<string, boolean>();

function ancestryMemoKey(cwd: string, a: string, b: string): string {
  let gd: string;
  try {
    gd = mainGitDir(cwd);
  } catch {
    gd = cwd;
  }
  return `${gd}\0${a}\0${b}`;
}

export function isAncestor(ancestor: string, descendant: string, cwd: string): boolean {
  const key = ancestryMemoKey(cwd, ancestor, descendant);
  if (isAncestorMemo.has(key)) {
    return isAncestorMemo.get(key)!;
  }
  const viaFs = isAncestorViaLoose(ancestor, descendant, cwd);
  if (viaFs !== undefined) {
    isAncestorMemo.set(key, viaFs);
    return viaFs;
  }
  const r = git(["merge-base", "--is-ancestor", ancestor, descendant], { cwd });
  const ok = r.status === 0;
  isAncestorMemo.set(key, ok);
  return ok;
}

export async function isAncestorAsync(ancestor: string, descendant: string, cwd: string): Promise<boolean> {
  const key = ancestryMemoKey(cwd, ancestor, descendant);
  if (isAncestorMemo.has(key)) {
    return isAncestorMemo.get(key)!;
  }
  const viaFs = isAncestorViaLoose(ancestor, descendant, cwd);
  if (viaFs !== undefined) {
    isAncestorMemo.set(key, viaFs);
    return viaFs;
  }
  const r = await gitAsync(["merge-base", "--is-ancestor", ancestor, descendant], { cwd });
  const ok = r.status === 0;
  isAncestorMemo.set(key, ok);
  return ok;
}

/**
 * True/false when both commits and the connecting parent graph are loose.
 * undefined means packed/missing objects — use git.
 */
function isAncestorViaLoose(ancestor: string, descendant: string, cwd: string): boolean | undefined {
  if (!CONCRETE_OBJECT_ID.test(ancestor) || !CONCRETE_OBJECT_ID.test(descendant)) {
    return undefined;
  }
  if (ancestor === descendant) {
    return true;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return undefined;
  }
  let gitDir: string;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return undefined;
  }
  const seen = new Set<string>();
  const stack = [descendant];
  while (stack.length > 0) {
    const sha = stack.pop()!;
    if (sha === ancestor) {
      return true;
    }
    if (seen.has(sha)) {
      continue;
    }
    seen.add(sha);
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return undefined;
    }
    for (const p of commitParentOids(obj.body)) {
      stack.push(p);
    }
  }
  return false;
}

/**
 * Resolve a remote ref to its current tip without fetching. Returns null when
 * the ref does not exist on the remote. Fails loudly on transport/config errors.
 */
export function remoteRefTip(remote: string, ref: string, cwd: string): string | null {
  const r = git(["ls-remote", remote, ref], { cwd });
  if (r.status !== 0) {
    throw new Error(`git ls-remote ${remote} ${ref} failed: ${r.stderr || r.stdout}`);
  }
  const line = r.stdout.trim().split(/\r?\n/).find(Boolean);
  return line ? (line.split(/\s+/)[0] ?? null) : null;
}

/**
 * SHA of the first commit on the current branch (root commit). Used as a
 * stable identity for path-move detection.
 */
// Root commit is immutable for a process lifetime unless history is rewritten.
// status/doctor/reconcile each ask once; memo by main gitdir collapses those.
const firstCommitMemo = new Map<string, string | null>();

export function firstCommit(cwd: string): string | null {
  let key: string;
  try {
    key = mainGitDir(cwd);
  } catch {
    key = cwd;
  }
  if (firstCommitMemo.has(key)) {
    return firstCommitMemo.get(key) ?? null;
  }
  // Fast path: walk loose commit objects from HEAD. Contract seeds and fresh
  // repos keep objects loose, so adopt/status skip `rev-list --max-parents=0`.
  // Multi-root or packed-only histories fall through so order matches git.
  const viaFs = firstCommitViaLooseObjects(cwd);
  if (viaFs !== undefined) {
    firstCommitMemo.set(key, viaFs);
    return viaFs;
  }
  const r = git(["rev-list", "--max-parents=0", "HEAD"], { cwd });
  if (r.status !== 0) {
    firstCommitMemo.set(key, null);
    return null;
  }
  const lines = r.stdout.trim().split(/\r?\n/).filter(Boolean);
  const sha = lines[lines.length - 1] ?? null;
  firstCommitMemo.set(key, sha);
  return sha;
}

/**
 * Single-root first commit via loose objects, or `undefined` to mean "use git"
 * (packed object, unreadable HEAD, multi-root). `null` means unborn/empty.
 */
function firstCommitViaLooseObjects(cwd: string): string | null | undefined {
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return undefined;
  }
  let headSha: string | null;
  try {
    headSha = readHeadDirect(cwd).sha;
  } catch {
    return undefined;
  }
  if (!headSha) {
    return null;
  }
  let gitDir: string;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return undefined;
  }
  const roots: string[] = [];
  const seen = new Set<string>();
  const stack = [headSha];
  while (stack.length > 0) {
    const sha = stack.pop()!;
    if (seen.has(sha)) {
      continue;
    }
    seen.add(sha);
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return undefined;
    }
    const parents = commitParentOids(obj.body);
    if (parents.length === 0) {
      roots.push(sha);
    } else {
      for (const p of parents) {
        stack.push(p);
      }
    }
  }
  if (roots.length === 1) {
    return roots[0]!;
  }
  // Multi-root: preserve git rev-list last-line ordering via spawn fallback.
  return undefined;
}

function commitParentOids(body: Buffer): string[] {
  const text = body.toString("utf8");
  const parents: string[] = [];
  for (const line of text.split(/\r?\n/)) {
    if (line.startsWith("parent ")) {
      parents.push(line.slice(7).trim());
      continue;
    }
    if (line.startsWith("author ")) {
      break;
    }
  }
  return parents;
}

export function originUrl(cwd: string): string | null {
  return localConfigValue(cwd, "remote.origin.url");
}

/**
 * Normalize a git remote URL to a canonical `owner/name` identity. Pure string
 * work with no git subprocess, so callers that already hold the origin URL can
 * expose the repository identity without any added latency. Handles https,
 * ssh://, and scp-style (git@host:owner/name) forms. Returns null when the URL
 * is absent or has fewer than two path segments to resolve.
 */
export function repositoryFromRemoteUrl(url: string | null): string | null {
  if (!url) {
    return null;
  }
  let remainder = url.trim();
  if (remainder === "") {
    return null;
  }
  // Strip a scheme (https://, ssh://, git://, ...) or an scp-style user@host:
  // prefix, leaving just the path portion that carries owner/name.
  const schemeMatch = remainder.match(/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//);
  if (schemeMatch) {
    remainder = remainder.slice(schemeMatch[0].length);
    const slash = remainder.indexOf("/");
    remainder = slash === -1 ? "" : remainder.slice(slash + 1);
  } else {
    const colon = remainder.indexOf(":");
    if (colon !== -1) {
      remainder = remainder.slice(colon + 1);
    }
  }
  remainder = remainder.replace(/\.git$/i, "");
  const segments = remainder.split("/").filter((segment) => segment.length > 0);
  if (segments.length < 2) {
    return null;
  }
  return segments.slice(-2).join("/");
}

export function relRepoPath(absPath: string, repoRoot: string): string {
  return path.relative(repoRoot, absPath).split("\\").join("/");
}
