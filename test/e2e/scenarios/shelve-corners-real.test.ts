import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("shelve / exec mode", () => {
  it("preserves the executable bit through shelve+unshelve", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["script.sh", "#!/bin/sh\necho hi\n", "first"]] });
    try {
      // Set exec mode via git's index (cross-platform safe).
      r.runGit(["update-index", "--chmod=+x", "script.sh"]);
      r.runGit(["commit", "-qm", "chmod +x"]);
      const src = await r.newCl("shelf-src");
      await r.open("edit", ["script.sh"], { cl: src, content: "#!/bin/sh\necho changed\n" });
      const sh = await r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Wipe local edit, then unshelve into a fresh CL.
      await r.runSd(["revert", "script.sh"]);
      r.runGit(["checkout", "--", "script.sh"]);
      const dst = await r.newCl("shelf-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      // Re-stage and inspect: index mode must remain 100755.
      r.runGit(["add", "script.sh"]);
      const mode = r.runGit(["ls-files", "-s", "script.sh"]).stdout.split(/\s+/)[0];
      assert.equal(mode, "100755",
        `exec bit lost across shelve: index mode is ${mode}, expected 100755`);
    } finally {
      r.destroy();
    }
  });
});
