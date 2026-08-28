// In-process rebase --onto for the zero-IO PAL.

import { buildCommit, type CommitIdentity } from "./objects.js";
import { mergeBlobs } from "./mergefile.js";

interface IndexEntry {
  mode: string;
  oid: string;
  path: string;
}

interface MemGitRepoLike {
  lsTreeRecursive(ref: string): Array<{ mode: string; oid: string; path: string }>;
  readObject(oid: string): { type: string; body: Buffer };
  writeBlob(content: Buffer): string;
  writeTreeFromEntries(entries: readonly IndexEntry[]): string;
  writeObject(type: string, body: Buffer): string;
  parseCommit(oid: string): { tree: string; parents: string[]; author: CommitIdentity; committer: CommitIdentity; message: string };
  tryResolveOid(spec: string): string | null;
  resolveHead(): string | null;
}

const EMPTY_TREE = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

export interface RebaseOutcome {
  ok: boolean;
  newTip?: string;
  conflictPaths?: string[];
}

function treeMap(repo: MemGitRepoLike, commitOrNull: string | null): Map<string, { mode: string; oid: string }> {
  const map = new Map<string, { mode: string; oid: string }>();
  if (!commitOrNull || commitOrNull === EMPTY_TREE) {
    return map;
  }
  for (const e of repo.lsTreeRecursive(commitOrNull)) {
    map.set(e.path, { mode: e.mode, oid: e.oid });
  }
  return map;
}

type MergeTreeResultContract = { tree: string; conflicts: string[] };
function mergeTree(
  repo: MemGitRepoLike,
  base: string | null,
  ours: string,
  theirs: string,
): MergeTreeResultContract {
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
      if (oOid) {
        entries.push({ mode: (o ?? t)!.mode, oid: oOid, path: p });
      }
      continue;
    }
    if (oOid === bOid) {
      if (tOid) {
        entries.push({ mode: t!.mode, oid: tOid, path: p });
      }
      continue;
    }
    if (tOid === bOid) {
      if (oOid) {
        entries.push({ mode: o!.mode, oid: oOid, path: p });
      }
      continue;
    }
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

export function rebaseOnto(repo: MemGitRepoLike, newbase: string, oldbase: string): RebaseOutcome {
  const newbaseOid = repo.tryResolveOid(newbase);
  const oldbaseOid = repo.tryResolveOid(oldbase);
  const head = repo.resolveHead();
  if (!newbaseOid || !head) {
    return { ok: false, conflictPaths: [] };
  }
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
