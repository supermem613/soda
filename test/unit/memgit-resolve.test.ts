import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildCommit, buildTree } from "../../src/platform/memgit/objects.js";
import { MemGitRepo } from "../../src/platform/memgit/repo.js";

describe("MemGitRepo rev-parse and path resolution", () => {
  it("resolves revisions, blob paths, and recursive listings in memory", () => {
    const repo = new MemGitRepo();
    const author = { name: "T", email: "t@t", when: 1700000000, tz: "+0000" };

    const blobA1 = repo.writeObject("blob", Buffer.from("a1\n"));
    const blobA2 = repo.writeObject("blob", Buffer.from("a2\n"));
    const blobF1 = repo.writeObject("blob", Buffer.from("f1\n"));

    const dirTree = repo.writeObject(
      "tree",
      buildTree([{ mode: "100644", name: "f.txt", oid: blobF1 }]).body,
    );
    const tree1 = repo.writeObject(
      "tree",
      buildTree([
        { mode: "100644", name: "a.txt", oid: blobA1 },
        { mode: "40000", name: "dir", oid: dirTree },
      ]).body,
    );
    const head1 = repo.writeObject(
      "commit",
      buildCommit({
        tree: tree1,
        parents: [],
        author,
        committer: author,
        message: "c1\n",
      }).body,
    );
    const tree2 = repo.writeObject(
      "tree",
      buildTree([
        { mode: "100644", name: "a.txt", oid: blobA2 },
        { mode: "40000", name: "dir", oid: dirTree },
      ]).body,
    );
    const head2 = repo.writeObject(
      "commit",
      buildCommit({
        tree: tree2,
        parents: [head1],
        author,
        committer: author,
        message: "c2\n",
      }).body,
    );

    repo.setRef("refs/heads/main", head2);
    repo.setHead("ref: refs/heads/main");

    assert.equal(repo.resolveRevToCommit("HEAD"), head2);
    assert.equal(repo.resolveRevToCommit("main"), head2);
    assert.equal(repo.resolveRevToCommit("HEAD~1"), head1);
    assert.equal(repo.resolveRevToCommit(`${head2}^{commit}`), head2);
    assert.equal(repo.resolveRevToCommit("HEAD~5"), null, "walking past root yields null");

    assert.equal(repo.lookupBlobAt("HEAD", "dir/f.txt"), blobF1);
    assert.equal(repo.lookupBlobAt("HEAD", "a.txt"), blobA2);
    assert.equal(repo.lookupBlobAt("HEAD~1", "a.txt"), blobA1);
    assert.equal(repo.lookupBlobAt("HEAD", "missing.txt"), null);

    const entries = repo.lsTreeRecursive("HEAD");
    assert.deepEqual(entries, [
      { mode: "100644", oid: blobA2, path: "a.txt" },
      { mode: "100644", oid: blobF1, path: "dir/f.txt" },
    ]);
    assert.equal(
      entries.map((e) => `${e.mode} blob ${e.oid}\t${e.path}`).join("\n"),
      `100644 blob ${blobA2}\ta.txt\n100644 blob ${blobF1}\tdir/f.txt`,
    );
    assert.equal(entries.map((e) => e.path).join("\n"), "a.txt\ndir/f.txt");
  });
});
