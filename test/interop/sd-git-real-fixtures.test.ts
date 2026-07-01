import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable, supportsRealGitFixtures } from "../e2e/harness.js";

const skipAll = !distAvailable();
const skipRealGitFixtures = skipAll || !supportsRealGitFixtures()
  ? "real-git fixture coverage is not available in the no-subprocess harness"
  : false;

describe("sd revert / real-git fixtures", () => {
  it("merge commit (multiple parents) is rejected", { skip: skipRealGitFixtures }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.runGit(["checkout", "-q", "-b", "feature"]);
      r.writeFile("b.txt", "b\n");
      r.runGit(["add", "b.txt"]);
      r.runGit(["commit", "-qm", "feat"]);
      r.runGit(["checkout", "-q", "main"]);
      r.runGit(["merge", "--no-ff", "-m", "merge", "feature"]);
      const mergeSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const revert = await r.runSd(["revert", mergeSha]);
      assert.notEqual(revert.status, 0);
      assert.match(json(revert).error ?? "", /merge|multiple parents/i);
    } finally {
      r.destroy();
    }
  });

  it("stale sha (commit no longer in git) → clean error, not crash", { skip: skipRealGitFixtures }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const cl = await seedAndSubmit(r, "a.txt", "b\n", "real");
      const sha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["reset", "--hard", "HEAD~1"]);
      r.runGit(["reflog", "expire", "--expire=now", "--all"]);
      r.runGit(["gc", "--prune=now", "--quiet"]);
      const revert = await r.runSd(["revert", cl || sha]);
      assert.notEqual(revert.status, 0);
      assert.match(json(revert).error ?? "", /not found|missing|unknown|object|not opened/i, `expected stale-sha error, got: ${revert.stdout}`);
    } finally {
      r.destroy();
    }
  });
});

describe("shelf / exec mode", () => {
  it("preserves the executable bit through shelf save and restore", { skip: skipRealGitFixtures }, async () => {
    const r = new TestRepo({ seed: [["script.sh", "#!/bin/sh\necho hi\n", "first"]] });
    try {
      r.runGit(["update-index", "--chmod=+x", "script.sh"]);
      r.runGit(["commit", "-qm", "chmod +x"]);
      const src = await r.newCl("shelf-src");
      await r.open("edit", ["script.sh"], { cl: src, content: "#!/bin/sh\necho changed\n" });
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);
      await r.runSd(["revert", "script.sh"]);
      r.runGit(["checkout", "--", "script.sh"]);
      const dst = await r.newCl("shelf-dst");
      const u = await r.runSd(["shelf", "restore", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      r.runGit(["add", "script.sh"]);
      const mode = r.runGit(["ls-files", "-s", "script.sh"]).stdout.split(/\s+/)[0];
      assert.equal(mode, "100755",
        `exec bit lost across shelve: index mode is ${mode}, expected 100755`);
    } finally {
      r.destroy();
    }
  });
});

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
