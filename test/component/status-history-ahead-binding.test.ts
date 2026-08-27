import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

// Regression: sd status and sd history must count local commits that are ahead of
// the cached remote-tracking ref refs/remotes/<remote>/<branch> named by the soda
// stream binding, even when the target repo has no git upstream configured. Soda
// keeps the target repo plain and never sets branch.<name>.merge, so ahead/behind
// must not depend on git @{upstream}. The computation stays purely local with no fetch.
function bindDefaultStream(r: TestRepo, remote: string, remoteBranch: string): void {
  const p = path.join(r.workspaceRepoDir(), "streams.json");
  const data = JSON.parse(fs.readFileSync(p, "utf8"));
  data.streams["default"] ??= { name: "default", createdAt: new Date().toISOString() };
  data.streams["default"].remote = remote;
  data.streams["default"].remoteBranch = remoteBranch;
  fs.writeFileSync(p, JSON.stringify(data));
}

describe("ahead/behind from a soda binding remote-tracking ref (no git upstream)", () => {
  it("counts local commits ahead of the cached origin/main in status and history", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      const baseSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      // Cache the remote tip the way a fetch/publish does, WITHOUT configuring a git
      // upstream. This mirrors the real soda-managed repo shape.
      assert.equal(r.runGit(["update-ref", "refs/remotes/origin/main", baseSha]).status, 0);
      // Establish the soda workspace and default stream (creates .sd + streams.json).
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0);
      bindDefaultStream(r, "origin", "main");
      // Two local commits that are not on origin/main.
      r.externalCommit("b.txt", "b\n", "c2");
      const headSha = r.externalCommit("c.txt", "c\n", "c3");

      const status = /* SAFETY: asserted as { data: { summary: { ahead: number; behind: number; head: string } }; }. */ JSON.parse((await r.runSdRaw(["status"])).stdout) as {
        data: { summary: { ahead: number; behind: number; head: string } };
      };
      assert.equal(status.data.summary.head, headSha, "status head is the advanced tip");
      assert.equal(status.data.summary.ahead, 2, "status reports 2 commits ahead of cached origin/main");
      assert.equal(status.data.summary.behind, 0, "status reports 0 behind");

      const history = /* SAFETY: asserted as { data: { streams: Array<{ name: string; ahead: number; commits: Array<{ sha: string }> }> }; }. */ JSON.parse((await r.runSdRaw(["history"])).stdout) as {
        data: { streams: Array<{ name: string; ahead: number; commits: Array<{ sha: string }> }> };
      };
      const def = history.data.streams.find((s) => s.name === "default");
      assert.ok(def, "history includes the default stream");
      assert.equal(def.ahead, 2, "history default stream reports 2 ahead");
      assert.equal(def.commits.length, 2, "history default stream lists the 2 unpushed commits");
    } finally {
      r.destroy();
    }
  });
});