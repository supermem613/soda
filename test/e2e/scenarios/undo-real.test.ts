// Real-git-only undo cases. These build commit states sd has no primitive to
// produce: a multi-parent merge commit and a gc-pruned (missing) object. They
// stay on the production PAL because the fixture itself is real git; the rest
// of undo runs in memory (undo.test.ts).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "../harness.js";

function json(res: { stdout: string }): { error?: string } {
  return JSON.parse(res.stdout);
}

async function seedAndSubmit(r: TestRepo, rel: string, content: string, desc: string): Promise<string> {
  const ed = await r.open("edit", [rel], { content });
  assert.equal(ed.status, 0, ed.stderr);
  const sub = await r.runSd(["submit", "-d", desc]);
  assert.equal(sub.status, 0, sub.stdout);
  return (JSON.parse(sub.stdout).data[0] as { cl: string }).cl;
}

describe("sd undo / real-git fixtures", () => {
  it("merge commit (multiple parents) is rejected", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.runGit(["checkout", "-q", "-b", "feature"]);
      r.writeFile("b.txt", "b\n");
      r.runGit(["add", "b.txt"]);
      r.runGit(["commit", "-qm", "feat"]);
      r.runGit(["checkout", "-q", "main"]);
      r.runGit(["merge", "--no-ff", "-m", "merge", "feature"]);
      const mergeSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const undo = await r.runSd(["undo", mergeSha]);
      assert.notEqual(undo.status, 0);
      assert.match(json(undo).error ?? "", /merge|multiple parents/i);
    } finally {
      r.destroy();
    }
  });

  it("stale sha (commit no longer in git) → clean error, not crash", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const cl = await seedAndSubmit(r, "a.txt", "b\n", "real");
      const sha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["reset", "--hard", "HEAD~1"]);
      r.runGit(["reflog", "expire", "--expire=now", "--all"]);
      r.runGit(["gc", "--prune=now", "--quiet"]);
      const undo = await r.runSd(["undo", cl || sha]);
      assert.notEqual(undo.status, 0);
      assert.match(json(undo).error ?? "", /not found|missing|unknown|object/i, `expected stale-sha error, got: ${undo.stdout}`);
    } finally {
      r.destroy();
    }
  });
});
