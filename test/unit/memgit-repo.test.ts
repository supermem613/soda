import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { MemGitRepo } from "../../src/platform/memgit/repo.js";
import { buildTree } from "../../src/platform/memgit/objects.js";

function buildExpectedTree(entries: Array<{ mode: string; oid: string; path: string }>, repo: MemGitRepo): string {
  const walk = (items: Array<{ mode: string; oid: string; path: string }>): string => {
    const treeEntries: Array<{ mode: string; name: string; oid: string }> = [];
    const buckets = new Map<string, Array<{ mode: string; oid: string; path: string }>>();
    for (const entry of items) {
      const slash = entry.path.indexOf("/");
      if (slash === -1) {
        treeEntries.push({ mode: entry.mode, name: entry.path, oid: entry.oid });
      } else {
        const name = entry.path.slice(0, slash);
        const rest = entry.path.slice(slash + 1);
        const bucket = buckets.get(name) ?? [];
        bucket.push({ ...entry, path: rest });
        buckets.set(name, bucket);
      }
    }
    for (const [name, childEntries] of buckets) {
      treeEntries.push({ mode: "40000", name, oid: walk(childEntries) });
    }
    return buildTree(treeEntries, repo.getObjectFormat()).oid;
  };
  return walk(entries);
}

function sortEntries(entries: Array<{ mode: string; oid: string; path: string }>) {
  return [...entries].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
}

describe("MemGitRepo tree round-trips in memory", () => {
  it("writeTree of nested paths builds the expected nested tree", () => {
    const repo = new MemGitRepo();
    const entries = [
      { mode: "100644", oid: "0".repeat(40), path: "a.txt" },
      { mode: "100644", oid: "1".repeat(40), path: "dir/b.txt" },
      { mode: "100755", oid: "2".repeat(40), path: "dir/run.sh" },
      { mode: "100644", oid: "3".repeat(40), path: "dir/sub/c.txt" },
      { mode: "100644", oid: "4".repeat(40), path: "z.txt" },
    ];
    for (const entry of entries) {
      repo.updateIndexAdd(entry.path, entry.mode, entry.oid);
    }
    const treeOid = repo.writeTree();
    assert.equal(treeOid, buildExpectedTree(entries, repo));
    assert.deepEqual(
      repo.readTreeEntries(treeOid).map((entry) => ({ mode: entry.mode, oid: entry.oid, path: entry.path })),
      sortEntries(entries),
    );
  });

  it("readTree then writeTree reproduces the same tree oid and entries", () => {
    const shared = { objects: new Map(), refs: new Map() };
    const repo = new MemGitRepo(shared);
    const entries = [
      { mode: "100644", oid: "a".repeat(40), path: "a.txt" },
      { mode: "100644", oid: "c".repeat(40), path: "dir/sub/c.txt" },
    ];
    for (const entry of entries) {
      repo.updateIndexAdd(entry.path, entry.mode, entry.oid);
    }
    const treeOid = repo.writeTree();

    const roundTrip = new MemGitRepo(shared);
    roundTrip.readTree(treeOid);
    assert.deepEqual(roundTrip.indexEntries(), sortEntries(entries));
    assert.equal(roundTrip.writeTree(), treeOid, "round-trip tree oid mismatch");
  });

  it("removing an index entry yields a tree without that path", () => {
    const repo = new MemGitRepo();
    const keep = { mode: "100644", oid: "5".repeat(40), path: "a.txt" };
    const drop = { mode: "100644", oid: "6".repeat(40), path: "dir/b.txt" };
    repo.updateIndexAdd(keep.path, keep.mode, keep.oid);
    repo.updateIndexAdd(drop.path, drop.mode, drop.oid);
    repo.updateIndexRemove(drop.path);

    const treeOid = repo.writeTree();
    assert.equal(treeOid, buildExpectedTree([keep], repo));
    assert.deepEqual(repo.indexEntries(), sortEntries([keep]));
    assert.deepEqual(repo.readTreeEntries(treeOid).map((entry) => ({ mode: entry.mode, oid: entry.oid, path: entry.path })), [keep]);
  });

  it("HEAD symref resolution follows refs", () => {
    const repo = new MemGitRepo();
    assert.equal(repo.resolveHead(), null, "unborn HEAD resolves to null");
    repo.setRef("refs/heads/main", "a".repeat(40));
    assert.equal(repo.resolveHead(), "a".repeat(40));
    repo.setHead("b".repeat(40));
    assert.equal(repo.resolveHead(), "b".repeat(40), "detached HEAD resolves to its oid");
  });
});
