import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { TestRepo } from "./harness.js";

interface RegionRecord {
  cl: string;
  worktreeStart: number;
  regionRef: string;
  sourceToken: string;
  displayRanges: Record<string, { worktreeStart: number; worktreeLines: number }>;
}

async function regions(repo: TestRepo): Promise<RegionRecord[]> {
  const result = await repo.runSd(["chunks", "f.txt"]);
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout).data;
}

describe("public ownership regions", () => {
  it("reports selected-CL display coordinates separately from full-work coordinates", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      repo.writeFile("f.txt", "extra\n1\n2\nA\n4\n");
      assert.equal((await repo.runSd(["chunk", "-c", a, "f.txt:4-4"])).status, 0);
      assert.deepEqual((await regions(repo)).map((row) => [row.worktreeStart, row.displayRanges]), [
        [1, { default: { worktreeStart: 1, worktreeLines: 1 } }],
        [4, { [a]: { worktreeStart: 3, worktreeLines: 1 } }],
      ]);
    } finally {
      repo.destroy();
    }
  });

  it("preserves outside whole-file ownership through partial move and unassign", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n6\n7\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      repo.writeFile("f.txt", "1\nA\n3\nB\n5\nC\n7\n");
      assert.equal((await repo.runSd(["assign", "-c", a, "f.txt"])).status, 0);
      assert.equal((await repo.runSd(["chunk", "-c", b, "f.txt:4-4"])).status, 0);
      assert.deepEqual((await regions(repo)).map((row) => [row.worktreeStart, row.cl]), [[2, a], [4, b], [6, a]]);
      assert.equal((await repo.runSd(["chunk", "-d", "f.txt:4-4"])).status, 0);
      assert.deepEqual((await regions(repo)).map((row) => [row.worktreeStart, row.cl]), [[2, a], [4, "default"], [6, a]]);
      assert.equal(repo.readBytes("f.txt").toString(), "1\nA\n3\nB\n5\nC\n7\n");
    } finally {
      repo.destroy();
    }
  });

  it("unassigns one duplicate edit without removing the sibling owner", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "s\nb\nx\nb\ny\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      repo.writeFile("f.txt", "s\nB\nx\nB\ny\n");
      assert.equal((await repo.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      assert.equal((await repo.runSd(["chunk", "-c", b, "f.txt:4-4"])).status, 0);
      assert.equal((await repo.runSd(["chunk", "-d", "f.txt:2-2"])).status, 0);
      assert.deepEqual((await regions(repo)).map((row) => [row.worktreeStart, row.cl]), [[2, "default"], [4, b]]);
    } finally {
      repo.destroy();
    }
  });

  it("retains a unique owner's region after a content re-edit", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      repo.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      assert.equal((await repo.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      repo.writeFile("f.txt", "1\nBB\n3\nD\n5\n");
      assert.deepEqual((await regions(repo)).map((row) => [row.worktreeStart, row.cl]), [[2, a], [4, "default"]]);
    } finally {
      repo.destroy();
    }
  });

  it("selects adjacent owners independently by source-bound region reference", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      repo.writeFile("f.txt", "1\n2\nB\n4\n5\n");
      assert.equal((await repo.runSd(["chunk", "-c", a, "f.txt:3-3"])).status, 0);
      repo.writeFile("f.txt", "1\n2\nB\nC\n5\n");
      const current = await regions(repo);
      assert.deepEqual(current.map((row) => [row.worktreeStart, row.cl]), [[3, a], [4, "default"]]);
      const added = current.find((row) => row.worktreeStart === 4)!;
      assert.match(added.regionRef, /^[0-9a-f]{64}$/);
      assert.match(added.sourceToken, /^[0-9a-f]{64}$/);
      const assigned = await repo.runSd(["chunk", "-c", b, `f.txt:@${added.regionRef}`]);
      assert.equal(assigned.status, 0, assigned.stderr);
      assert.deepEqual((await regions(repo)).map((row) => [row.worktreeStart, row.cl]), [[3, a], [4, b]]);
    } finally {
      repo.destroy();
    }
  });
});
