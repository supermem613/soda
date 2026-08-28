// sd sidequest list must report each entry's scope so global sidequests are
// distinguishable from repo-local ones.
//
// Scope is derived from the listing context: an entry that resolves to the
// current repo identity is reported as `repo-local`, and an entry listed from
// outside any repo is reported as `global`.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "./harness.js";

/** A throwaway directory guaranteed not to be inside any git repo. */
function nonRepoDir(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-scope-")));
}

describe("sd sidequest list — scope metadata", () => {
  it("labels a sidequest repo-local in its repo and global from outside any repo", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const elsewhere = nonRepoDir();
    try {
      const start = await r.runSd(["sidequest", "start", "feat"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

      // Listed from inside the origin repo: the entry is repo-local.
      const inRepo = await r.runSd(["sidequest", "list"]);
      assert.equal(inRepo.status, 0, `in-repo list failed: ${inRepo.stderr || inRepo.stdout}`);
      const inRepoData = /* SAFETY: asserted as Array<{ name: string; scope: string }>. */ JSON.parse(inRepo.stdout).data as Array<{ name: string; scope: string }>;
      const local = inRepoData.find((d) => d.name === "feat");
      assert.ok(local, "the sidequest is listed from inside its repo");
      assert.equal(local!.scope, "repo-local", "an entry resolved under the current repo identity is repo-local");

      // Listed from outside any repo: the entry is global.
      const outside = await r.runSdIn(elsewhere, ["sidequest", "list"]);
      assert.equal(outside.status, 0, `outside list failed: ${outside.stderr || outside.stdout}`);
      const outsideData = /* SAFETY: asserted as Array<{ name: string; scope: string }>. */ JSON.parse(outside.stdout).data as Array<{ name: string; scope: string }>;
      const global = outsideData.find((d) => d.name === "feat");
      assert.ok(global, "the sidequest is listed from outside any repo");
      assert.equal(global!.scope, "global", "an entry listed with no repo context is global");
    } finally {
      r.destroy();
      fs.rmSync(elsewhere, { recursive: true, force: true });
    }
  });
});
