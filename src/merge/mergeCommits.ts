import crypto from "node:crypto";
import { fs } from "../platform/hostFs.js";
import { git, catBlobsBatch, hashObjectStdin, lsTreeRecursiveZCached } from "../git/plumbing.js";
import { mainGitDir } from "../git/head.js";
import { writeLoose } from "../git/objectdb.js";
import { buildTree as buildTreeObject, type TreeEntry as ObjectTreeEntry } from "../git/objects.js";
import { requireGitBackend } from "../platform/proc.js";
import { mergeTips } from "./mergeTips.js";

/** A blob entry in a commit tree: its mode and sha. */
interface TreeEntry {
  mode: string;
  sha: string;
}

/** The two commit tips to merge over their base, all as commit/tree shas. */
export interface MergeCommitsTips {
  base: string | null;
  ours: string;
  theirs: string;
}

/** One conflicted path: the three sides as base64 (null when a side is absent),
 *  their file modes, the marker bytes to materialize, and the cache key. */
export interface MergeConflictRecord {
  path: string;
  base: string | null;
  ours: string | null;
  theirs: string | null;
  baseMode: string | null;
  oursMode: string | null;
  theirsMode: string | null;
  markerBytes: Buffer;
  tripleHash: string;
}

/** A worktree write the caller must flush: bytes to write (or null to delete)
 *  and the file mode to apply (null for a delete). */
export interface CleanWrite {
  path: string;
  bytes: Buffer | null;
  mode: string | null;
}

/**
 * The result of merging two commit tips. The engine NEVER writes the worktree:
 * it returns the merged `tree` (conflict paths hold the incoming side as a
 * placeholder, overwritten at finalize from the resolved bytes), the structured
 * conflicts, and the clean worktree writes the caller flushes. `conflicts` empty
 * means the merge is clean and `tree` is the final 2-parent tree.
 */
export interface MergeCommitsResult {
  tree: string;
  conflicts: MergeConflictRecord[];
  cleanWrites: CleanWrite[];
}

function lsTree(ref: string, repoRoot: string): Map<string, TreeEntry> {
  const r = lsTreeRecursiveZCached(ref, repoRoot);
  if (r.status !== 0) {
    throw new Error(`git ls-tree ${ref} failed: ${r.stderr.trim()}`);
  }
  const out = new Map<string, TreeEntry>();
  for (const record of r.stdout.split("\0")) {
    if (!record) {
      continue;
    }
    const tab = record.indexOf("\t");
    if (tab < 0) {
      continue;
    }
    const meta = record.slice(0, tab);
    const p = record.slice(tab + 1);
    const m = meta.match(/^(\d+) (\w+) ([0-9a-f]+)$/);
    if (!m || m[2] !== "blob") {
      // Skip submodules and trees: only blobs participate in the merge.
      continue;
    }
    out.set(p, { mode: m[1], sha: m[3] });
  }
  return out;
}

function blobFrom(entry: TreeEntry | null, cache: Map<string, Buffer | null>): Buffer | null {
  if (entry === null) {
    return null;
  }
  const bytes = cache.get(entry.sha);
  if (bytes === undefined || bytes === null) {
    throw new Error(`git cat-file failed for ${entry.sha}`);
  }
  return bytes;
}

/** Full tree-entry identity: mode AND sha, or null when the path is absent. A
 *  mode-only change (same bytes, different exec bit) is a real change here. */
function entryId(entry: TreeEntry | null): string | null {
  return entry === null ? null : `${entry.mode}:${entry.sha}`;
}

function toB64(b: Buffer | null): string | null {
  return b === null ? null : b.toString("base64");
}

/**
 * The resolution-cache key over the full conflict identity: each side's bytes AND
 * its file mode. A null side is a distinct marker so add/add and edit/edit never
 * collide. The mode is folded in so a byte-identical triple with a different exec
 * bit is a DISTINCT key: a 100644 resolution must never auto-apply onto a 100755
 * recurrence (or vice versa), which would break the accepted-side exec-bit
 * contract. The side bytes remain recoverable from the conflict record, so this
 * stays a perfect content key for an LLM or a portable rerere cache.
 */
export function tripleHash(
  base: Buffer | null,
  ours: Buffer | null,
  theirs: Buffer | null,
  baseMode: string | null,
  oursMode: string | null,
  theirsMode: string | null,
): string {
  const h = crypto.createHash("sha256");
  const sides: Array<[Buffer | null, string | null]> = [
    [base, baseMode],
    [ours, oursMode],
    [theirs, theirsMode],
  ];
  for (const [side, mode] of sides) {
    if (side === null) {
      h.update("\x00null\x00");
    } else {
      h.update(Buffer.from(`${side.length}:`, "utf8"));
      h.update(side);
    }
    h.update(Buffer.from(`m:${mode ?? "none"}\x00`, "utf8"));
  }
  return h.digest("hex");
}

/**
 * Merge `ours` and `theirs` over `base` at the tree level, reusing the per-file
 * `mergeTips` blob engine for every changed path. Clean paths are combined into
 * the returned `tree` (built over `theirs` so an incoming-only change is already
 * present); a real overlap is recorded as a structured conflict with marker bytes
 * the caller materializes after the records are durable.
 *
 * `scratchIndex` is a caller-owned GIT_INDEX_FILE so the tree is built without
 * ever touching the user's index or entering a working-tree merge.
 */
export async function mergeCommits(
  repoRoot: string,
  tips: MergeCommitsTips,
  scratchIndex: string,
): Promise<MergeCommitsResult> {
  const { base, ours, theirs } = tips;
  const baseMap = base ? lsTree(base, repoRoot) : new Map<string, TreeEntry>();
  const oursMap = lsTree(ours, repoRoot);
  const theirsMap = lsTree(theirs, repoRoot);

  const allPaths = new Set<string>([...baseMap.keys(), ...oursMap.keys(), ...theirsMap.keys()]);

  // Collect every blob the merge will read, then fetch them in one batched
  // `cat-file --batch` instead of one `cat-file blob <sha>` spawn per side per
  // changed path. Mirrors the read decisions of the main loop below exactly, so
  // the lazy economy holds: only changed paths' blobs are read.
  const neededShas = new Set<string>();
  for (const p of allPaths) {
    const b = baseMap.get(p) ?? null;
    const o = oursMap.get(p) ?? null;
    const t = theirsMap.get(p) ?? null;
    const changedOurs = entryId(o) !== entryId(b);
    const changedTheirs = entryId(t) !== entryId(b);
    if (!changedOurs) {
      if (changedTheirs && t) {
        neededShas.add(t.sha);
      }
      continue;
    }
    if (!changedTheirs) {
      if (o) {
        neededShas.add(o.sha);
      }
      continue;
    }
    if (b) {
      neededShas.add(b.sha);
    }
    if (o) {
      neededShas.add(o.sha);
    }
    if (t) {
      neededShas.add(t.sha);
    }
  }
  const blobCache = await catBlobsBatch([...neededShas], repoRoot);

  const conflicts: MergeConflictRecord[] = [];
  const cleanWrites: CleanWrite[] = [];
  // Index edits to apply over `theirs` to build the merged tree. A conflict path
  // is left at `theirs` (placeholder) and overwritten at finalize.
  const indexEdits: Array<{ path: string; entry: TreeEntry | null } | { path: string; mode: string; bytes: Buffer }> = [];

  for (const p of allPaths) {
    const b = baseMap.get(p) ?? null;
    const o = oursMap.get(p) ?? null;
    const t = theirsMap.get(p) ?? null;

    const changedOurs = entryId(o) !== entryId(b);
    const changedTheirs = entryId(t) !== entryId(b);

    // An incoming-only change is already in `theirs` (the tree seed) and matches
    // the merged result, but the worktree sits at `ours`, so it still needs a
    // worktree write. A path neither side changed needs nothing.
    if (!changedOurs) {
      if (changedTheirs) {
        cleanWrites.push({ path: p, bytes: blobFrom(t, blobCache), mode: t?.mode ?? null });
      }
      continue;
    }
    if (!changedTheirs) {
      // Ours-only change: apply ours to the tree and the worktree.
      indexEdits.push({ path: p, entry: o });
      cleanWrites.push({ path: p, bytes: blobFrom(o, blobCache), mode: o?.mode ?? null });
      continue;
    }

    // Both sides changed this path. Defer to the blob engine.
    const baseBuf = blobFrom(b, blobCache);
    const oursBuf = blobFrom(o, blobCache);
    const theirsBuf = blobFrom(t, blobCache);
    const outcome = mergeTips(repoRoot, { base: baseBuf, ours: oursBuf, theirs: theirsBuf });

    if (outcome.kind === "clean-delete") {
      indexEdits.push({ path: p, entry: null });
      cleanWrites.push({ path: p, bytes: null, mode: null });
      continue;
    }
    if (outcome.kind === "clean-write") {
      const mode = (o ?? t)?.mode ?? "100644";
      indexEdits.push({ path: p, mode, bytes: outcome.bytes });
      cleanWrites.push({ path: p, bytes: outcome.bytes, mode });
      continue;
    }

    // Conflict: record the structured sides + marker bytes; leave the tree at
    // `theirs` as a placeholder the finalize overwrites with resolved bytes.
    conflicts.push({
      path: p,
      base: toB64(baseBuf),
      ours: toB64(oursBuf),
      theirs: toB64(theirsBuf),
      baseMode: b?.mode ?? null,
      oursMode: o?.mode ?? null,
      theirsMode: t?.mode ?? null,
      markerBytes: outcome.markerBytes,
      tripleHash: tripleHash(baseBuf, oursBuf, theirsBuf, b?.mode ?? null, o?.mode ?? null, t?.mode ?? null),
    });
  }

  const tree = buildTree(repoRoot, theirs, indexEdits, scratchIndex);
  return { tree, conflicts, cleanWrites };
}

export function buildTree(
  repoRoot: string,
  seedRef: string,
  edits: Array<{ path: string; entry: TreeEntry | null } | { path: string; mode: string; bytes: Buffer }>,
  scratchIndex: string,
): string {
  const viaFs = buildTreeViaFs(repoRoot, seedRef, edits);
  if (viaFs !== null) {
    return viaFs;
  }
  if (fs.existsSync(scratchIndex)) {
    fs.rmSync(scratchIndex, { force: true });
  }
  const env = { ...process.env, GIT_INDEX_FILE: scratchIndex };

  const rt = git(["read-tree", seedRef], { cwd: repoRoot, env });
  if (rt.status !== 0) {
    throw new Error(`git read-tree ${seedRef} failed: ${rt.stderr.trim()}`);
  }

  for (const e of edits) {
    if ("bytes" in e) {
      // Merge bytes are composed from stored blobs, so they are already in Git's clean form.
      const blob = hashObjectStdin(e.bytes, repoRoot);
      const u = git(["update-index", "--add", "--cacheinfo", `${e.mode},${blob},${e.path}`], { cwd: repoRoot, env });
      if (u.status !== 0) {
        throw new Error(`git update-index failed for ${e.path}: ${u.stderr.trim()}`);
      }
    } else if (e.entry === null) {
      const u = git(["update-index", "--force-remove", "--", e.path], { cwd: repoRoot, env });
      if (u.status !== 0) {
        throw new Error(`git update-index --force-remove failed for ${e.path}: ${u.stderr.trim()}`);
      }
    } else {
      const u = git(
        ["update-index", "--add", "--cacheinfo", `${e.entry.mode},${e.entry.sha},${e.path}`],
        { cwd: repoRoot, env },
      );
      if (u.status !== 0) {
        throw new Error(`git update-index failed for ${e.path}: ${u.stderr.trim()}`);
      }
    }
  }

  const wt = git(["write-tree"], { cwd: repoRoot, env });
  if (wt.status !== 0) {
    throw new Error(`git write-tree failed: ${wt.stderr.trim()}`);
  }
  return wt.stdout.trim();
}

/**
 * Build a merged tree without scratch-index git: seed blob map + edits, then
 * write nested tree objects loose. MemoryPal and packed-only graphs fall through.
 * Seed maps only include blob/symlink/gitlink leaves (same as ls-tree -r blobs);
 * empty intermediate trees match git write-tree over a blob-only index edit set.
 */
function buildTreeViaFs(
  repoRoot: string,
  seedRef: string,
  edits: Array<{ path: string; entry: TreeEntry | null } | { path: string; mode: string; bytes: Buffer }>,
): string | null {
  if (requireGitBackend().hasRepo?.(repoRoot) === true) {
    return null;
  }
  try {
    const gitDir = mainGitDir(repoRoot);
    const seed = lsTree(seedRef, repoRoot);
    const map = new Map(seed);
    for (const e of edits) {
      if ("bytes" in e) {
        const blob = hashObjectStdin(e.bytes, repoRoot);
        map.set(e.path, { mode: e.mode, sha: blob });
      } else if (e.entry === null) {
        map.delete(e.path);
      } else {
        map.set(e.path, e.entry);
      }
    }
    return writeBlobPathMapTree(gitDir, map);
  } catch {
    return null;
  }
}

type TreeNode = {
  files: Map<string, TreeEntry>;
  dirs: Map<string, TreeNode>;
};

function writeBlobPathMapTree(gitDir: string, blobs: Map<string, TreeEntry>): string {
  const root: TreeNode = { files: new Map(), dirs: new Map() };
  for (const [p, ent] of blobs) {
    const parts = p.split("/").filter(Boolean);
    if (parts.length === 0) {
      throw new Error(`invalid tree path: ${JSON.stringify(p)}`);
    }
    let node = root;
    for (let i = 0; i < parts.length - 1; i += 1) {
      const name = parts[i]!;
      let child = node.dirs.get(name);
      if (!child) {
        child = { files: new Map(), dirs: new Map() };
        node.dirs.set(name, child);
      }
      node = child;
    }
    node.files.set(parts[parts.length - 1]!, ent);
  }

  const writeNode = (node: TreeNode): string => {
    const entries: ObjectTreeEntry[] = [];
    for (const [name, ent] of node.files) {
      entries.push({ mode: ent.mode, name, oid: ent.sha });
    }
    for (const [name, child] of node.dirs) {
      entries.push({ mode: "40000", name, oid: writeNode(child) });
    }
    const { oid, body } = buildTreeObject(entries);
    writeLoose(gitDir, oid, "tree", body);
    return oid;
  };
  return writeNode(root);
}

/**
 * The set of paths that differ between `base` and EITHER tip: the paths the merge
 * touched. Finalize rebuilds the merged tree by overlaying the resolved worktree
 * bytes for exactly these paths onto `ours`, so a side that did not change a path
 * never has its bytes re-derived.
 */
export function unionChangedPaths(
  repoRoot: string,
  base: string | null,
  ours: string,
  theirs: string,
): string[] {
  const baseMap = base ? lsTree(base, repoRoot) : new Map<string, TreeEntry>();
  const oursMap = lsTree(ours, repoRoot);
  const theirsMap = lsTree(theirs, repoRoot);
  const all = new Set<string>([...baseMap.keys(), ...oursMap.keys(), ...theirsMap.keys()]);
  const changed: string[] = [];
  for (const p of all) {
    const b = entryId(baseMap.get(p) ?? null);
    const o = entryId(oursMap.get(p) ?? null);
    const t = entryId(theirsMap.get(p) ?? null);
    if (o !== b || t !== b) {
      changed.push(p);
    }
  }
  return changed;
}
