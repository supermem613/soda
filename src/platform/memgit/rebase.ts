// In-process rebase --onto for the zero-IO PAL. soda's local stream
// integration runs `git rebase --onto <newbase> <oldbase> HEAD`: it replays the
// commits in (oldbase..HEAD] onto newbase. This module does that replay against
// the in-memory object store, 3-way merging each commit's change onto the
// growing new base via the handrolled blob merge, and reports the unmerged
// paths on the first conflict so soda's own carry/abort path takes over.
//
// soda never resolves an in-rebase conflict; on conflict it reads the unmerged
// paths (diff --name-only --diff-filter=U) and aborts. So this never has to
// write conflict markers to the worktree or move HEAD on conflict -- it just
// returns the conflict paths and leaves the pre-rebase state untouched.

import { MemGitRepo, type IndexEntry } from "./repo.js";
import { buildCommit, type CommitIdentity } from "./objects.js";
import { mergeBlobs } from "./mergefile.js";

const EMPTY_TREE = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

export interface RebaseOutcome {
  ok: boolean;
  newTip?: string;
  conflictPaths?: string[];
}

/** path -> {mode, oid} for a commit (or null = empty). */
function treeMap(repo: MemGitRepo, commitOrNull: string | null): Map<string, { mode: string; oid: string }> {
  const map = new Map<string, { mode: string; oid: string }>();
  if (!commitOrNull || commitOrNull === EMPTY_TREE) {
    return map;
  }
  for (const e of repo.lsTreeRecursive(commitOrNull)) {
    map.set(e.path, { mode: e.mode, oid: e.oid });
  }
  return map;
}

/**
 * 3-way merge the change (base->theirs) onto ours, all given as commit oids.
 * Returns the merged tree oid and the list of paths that conflicted.
 */
function mergeTree(
  repo: MemGitRepo,
  base: string | null,
  ours: string,
  theirs: string,
): { tree: string; conflicts: string[] } {
  const baseMap = treeMap(repo, base);
  const oursMap = treeMap(repo, ours);
  const theirsMap = treeMap(repo, theirs);
  const paths = new Set<string>([...oursMap.keys(), ...theirsMap.keys(), ...baseMap.keys()]);
  const entries: IndexEntry[] = [];
  const conflicts: string[] = [];

  for (const p of paths) {
    const o = oursMap.get(p);
    const t = theirsMap.get(p);
    const b = baseMap.get(p);
    const oOid = o?.oid ?? null;
    const tOid = t?.oid ?? null;
    const bOid = b?.oid ?? null;
    if (oOid === tOid) {
      // Both sides agree (same content, or both deleted).
      if (oOid) {
        entries.push({ mode: (o ?? t)!.mode, oid: oOid, path: p });
      }
      continue;
    }
    if (oOid === bOid) {
      // ours unchanged from base: take theirs.
      if (tOid) {
        entries.push({ mode: t!.mode, oid: tOid, path: p });
      }
      continue;
    }
    if (tOid === bOid) {
      // theirs unchanged from base: take ours.
      if (oOid) {
        entries.push({ mode: o!.mode, oid: oOid, path: p });
      }
      continue;
    }
    // Both sides changed differently: content merge.
    const oursBuf = oOid ? repo.readObject(oOid).body : Buffer.alloc(0);
    const baseBuf = bOid ? repo.readObject(bOid).body : Buffer.alloc(0);
    const theirsBuf = tOid ? repo.readObject(tOid).body : Buffer.alloc(0);
    const merged = mergeBlobs(oursBuf, baseBuf, theirsBuf, {
      ourLabel: "ours",
      baseLabel: "base",
      theirLabel: "theirs",
    });
    if (merged.conflicts > 0) {
      conflicts.push(p);
    }
    const oid = repo.writeBlob(merged.bytes);
    entries.push({ mode: (o ?? t)?.mode ?? "100644", oid, path: p });
  }

  const tree = entries.length > 0 ? repo.writeTreeFromEntries(entries) : EMPTY_TREE;
  return { tree, conflicts };
}

/**
 * Replay (oldbase..HEAD] onto newbase. On a clean replay the new commits are
 * written and the rebased tip is returned; on the first conflicting commit the
 * unmerged paths are returned and no ref is moved.
 */
export function rebaseOnto(repo: MemGitRepo, newbase: string, oldbase: string): RebaseOutcome {
  const newbaseOid = repo.tryResolveOid(newbase);
  const oldbaseOid = repo.tryResolveOid(oldbase);
  const head = repo.resolveHead();
  if (!newbaseOid || !head) {
    return { ok: false, conflictPaths: [] };
  }
  // First-parent chain from HEAD back to (exclusive) oldbase.
  const commits: string[] = [];
  let c: string | null = head;
  while (c && c !== oldbaseOid) {
    commits.push(c);
    c = repo.parseCommit(c).parents[0] ?? null;
  }
  commits.reverse();

  let baseTip = newbaseOid;
  for (const commit of commits) {
    const parent = repo.parseCommit(commit).parents[0] ?? null;
    const merged = mergeTree(repo, parent, baseTip, commit);
    if (merged.conflicts.length > 0) {
      return { ok: false, conflictPaths: merged.conflicts };
    }
    const meta = repo.parseCommit(commit);
    const author: CommitIdentity = { ...meta.author };
    const committer: CommitIdentity = { ...meta.committer };
    const { oid, body } = buildCommit({
      tree: merged.tree,
      parents: [baseTip],
      author,
      committer,
      message: meta.message,
    });
    repo.writeObject("commit", body);
    baseTip = oid;
  }
  return { ok: true, newTip: baseTip };
}
