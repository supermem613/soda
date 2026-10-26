import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { RealSdRepo } from "../../support/realSdRepo.js";
import { statusPorcelainWithIgnoreRulesV1Z } from "../../../src/git/ops.js";
import { hashObjectWriteBatch, hashObjectWriteBatchAsync } from "../../../src/git/plumbing.js";
import { hashBlob } from "../../../src/git/objects.js";

describe("sd add ignored paths with real Git", () => {
  it("scopes force-add to a literal directory and honors nested ignores without force", async () => {
    const r = new RealSdRepo({ seed: "plain" });
    try {
      r.writeFile(".gitignore", "*.bin\n");
      r.writeFile("vendor[1]/.gitignore", "nested/\n");
      r.writeFile("vendor[1]/visible.txt", "visible\n");
      r.writeFile("vendor[1]/data.bin", "binary fixture\n");
      r.writeFile("vendor[1]/nested/child.txt", "nested fixture\n");
      r.writeFile("vendor1/other.bin", "other fixture\n");
      const normal = statusPorcelainWithIgnoreRulesV1Z(r.cwd, ["vendor[1]"], false);
      assert.equal(normal.status, 0, normal.stderr || normal.stdout);
      assert.deepEqual(normal.stdout.split("\0").filter(Boolean).map((entry) => entry.slice(3)), ["vendor[1]/.gitignore", "vendor[1]/visible.txt"]);
      const forced = statusPorcelainWithIgnoreRulesV1Z(r.cwd, ["vendor[1]"], true);
      assert.equal(forced.status, 0, forced.stderr || forced.stdout);
      assert.deepEqual(forced.stdout.split("\0").filter(Boolean).map((entry) => entry.slice(3)).sort(), [
        "vendor[1]/.gitignore", "vendor[1]/data.bin", "vendor[1]/nested/child.txt", "vendor[1]/visible.txt",
      ]);
    } finally {
      r.destroy();
    }
  });

  it("force-adds ignored files beyond the Windows MAX_PATH boundary", async () => {
    const r = new RealSdRepo({ seed: "plain" });
    try {
      let directory = "upstream";
      // MAX_PATH is the external Windows boundary from the reported Git workaround.
      while (path.join(r.cwd, directory, "source.txt").length <= 260) {
        directory += "/nested-upstream-source";
      }
      const rel = `${directory}/source.txt`;
      r.writeFile(".gitignore", "upstream/\n");
      r.writeFile(rel, "long path content\n");
      const added = statusPorcelainWithIgnoreRulesV1Z(r.cwd, ["upstream"], true);
      assert.equal(added.status, 0, added.stderr || added.stdout);
      assert.deepEqual(added.stdout.split("\0").filter(Boolean).map((entry) => entry.slice(3)), [rel]);
      const expected = [hashBlob(Buffer.from("long path content\n"))];
      assert.deepEqual(hashObjectWriteBatch([rel], r.cwd), expected);
      assert.deepEqual(await hashObjectWriteBatchAsync([rel], r.cwd), expected);
    } finally {
      r.destroy();
    }
  });
});
