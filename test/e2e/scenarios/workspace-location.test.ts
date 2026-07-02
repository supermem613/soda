// E2E scenarios for workspace location: per-repo state lives in <repo>/.sd
// (sibling of .git), not in ~/.sd. soda writes /.sd/ to .git/info/exclude so
// the directory never shows up as untracked. No backwards-compat with the old
// ~/.sd/repos layout is intended.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("workspace location / in-repo .sd", () => {
  it("stores pending state under <repo>/.sd, not ~/.sd", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"]); // forces auto-discovery to persist the open

      const inRepo = path.join(r.cwd, ".sd", "worktrees", "main", "pending.json");
      assert.ok(fs.existsSync(inRepo), `expected pending.json at ${inRepo}`);

      const homeRepos = path.join(r.home, ".sd", "repos");
      assert.ok(!fs.existsSync(homeRepos), "no per-repo state should land under ~/.sd/repos");
    } finally {
      r.destroy();
    }
  });

  it("keeps shelves under <repo>/.sd/shelves", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const cl = await r.newCl("side");
      await r.open("edit", ["a.txt"], { cl, content: "a changed\n" });
      const shelve = await r.runSd(["shelf", "save", cl]);
      assert.equal(shelve.status, 0, shelve.stderr);

      const shelfDir = path.join(r.cwd, ".sd", "shelves");
      assert.ok(fs.existsSync(shelfDir), "shelves dir under <repo>/.sd");
      assert.ok(
        fs.readdirSync(shelfDir).some((f) => f.endsWith(".dpk")),
        "a .dpk shelf was written in-repo",
      );
    } finally {
      r.destroy();
    }
  });

  it("adds /.sd/ to .git/info/exclude so it is never untracked", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.runSd(["change", "bootstrap"]); // mutating commands bootstrap the workspace

      const excludePath = path.join(r.cwd, ".git", "info", "exclude");
      assert.ok(fs.existsSync(excludePath), "git info/exclude exists");
      const body = fs.readFileSync(excludePath, "utf8");
      assert.match(body, /^\/\.sd\/$/m, "exclude pins /.sd/");

      // git must not see .sd as an untracked path.
      const status = r.runGit(["status", "--porcelain", "--untracked-files=all"]).stdout;
      assert.doesNotMatch(status, /\.sd/, ".sd must not appear in git status");
    } finally {
      r.destroy();
    }
  });
});
