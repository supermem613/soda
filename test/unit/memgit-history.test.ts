import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildCommit } from "../../src/platform/memgit/objects.js";
import { MemGitRepo } from "../../src/platform/memgit/repo.js";

describe("MemGitRepo history reads", () => {
  it("tracks ancestry, merge-base, and reachability without git subprocesses", () => {
    const repo = new MemGitRepo();
    const author = { name: "T", email: "t@t", when: 1700000000, tz: "+0000" };

    const commit = (parents: string[], message: string): string => {
      const body = buildCommit({
        tree: "1111111111111111111111111111111111111111",
        parents,
        author,
        committer: author,
        message,
      });
      return repo.writeObject("commit", body.body);
    };

    // A -> B -> C
    //        \-> D , and M merges C + D
    const a = commit([], "A\n");
    const b = commit([a], "B\n");
    const c = commit([b], "C\n");
    const d = commit([b], "D\n");
    const m = commit([c, d], "M\n");

    assert.equal(repo.isAncestor(a, c), true);
    assert.equal(repo.isAncestor(c, a), false);
    assert.equal(repo.isAncestor(b, m), true);

    assert.equal(repo.mergeBase(c, d), b);
    assert.equal(repo.revListCount(b, m), 3);
    assert.equal(repo.countReachable(m), 5);
    assert.deepEqual(repo.rootCommits(m), [a]);
    assert.equal(repo.rootCommits(m)[0], a);
  });
});
