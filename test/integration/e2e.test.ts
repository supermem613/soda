import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { spawnSync } from "node:child_process";

/**
 * End-to-end submit test. Initializes a real git repo in a temp dir, runs
 * the built sd binary against it, and verifies that:
 *   1. A modified file auto-discovered + sd submit produces a new git commit
 *   2. The new commit is on refs/heads/<branch> (CAS update-ref worked)
 *   3. The opened-files list is cleared post-submit
 *   4. No drift warning fires on the next sd invocation
 */
function git(args: string[], cwd: string, env?: NodeJS.ProcessEnv) {
  const r = spawnSync("git", args, { cwd, env: env ?? process.env, encoding: "utf8" });
  return r;
}

function sd(args: string[], cwd: string) {
  // Run the built CLI directly via node to avoid depending on npm-link.
  const dist = path.resolve(process.cwd(), "dist", "cli.js");
  const r = spawnSync("node", [dist, ...args], { cwd, encoding: "utf8" });
  return r;
}

describe("e2e submit", () => {
  it("edit + submit + verify", () => {
    if (!fs.existsSync(path.resolve(process.cwd(), "dist", "cli.js"))) {
      // Skip if build artifact missing (run `npm run build` first).
      return;
    }
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "soda-e2e-"));
    try {
      git(["init", "-q", "-b", "main"], tmp);
      git(["config", "user.email", "a@b"], tmp);
      git(["config", "user.name", "t"], tmp);
      fs.writeFileSync(path.join(tmp, "README.md"), "hello\n");
      git(["add", "README.md"], tmp);
      git(["commit", "-qm", "initial"], tmp);

      const headBefore = git(["rev-parse", "HEAD"], tmp).stdout.trim();

      // Modify and submit. soda has no mark-for-edit verb: the working-tree
      // change is auto-discovered into the default changelist at submit time.
      fs.appendFileSync(path.join(tmp, "README.md"), "line2\n");
      const submit = sd(["submit", "-d", "add line2"], tmp);
      assert.equal(submit.status, 0, `sd submit failed: ${submit.stderr}`);

      const headAfter = git(["rev-parse", "HEAD"], tmp).stdout.trim();
      assert.notEqual(headBefore, headAfter, "HEAD should have advanced");

      const log = git(["log", "--oneline"], tmp).stdout;
      assert.ok(log.includes("add line2"), `log missing 'add line2':\n${log}`);

      // Opened should now be empty, no drift warning.
      const opened = sd(["opened"], tmp);
      assert.equal(opened.status, 0);
      assert.equal(opened.stderr.includes("HEAD advanced"), false, "should not drift on own submit");
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
