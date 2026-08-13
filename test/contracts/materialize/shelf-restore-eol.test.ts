import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { writeLocalAutocrlf } from "../git/plain-seed.js";
import { RealSdRepo } from "../../support/realSdRepo.js";
import { workspaceToDepot } from "../../../src/domain/depotPath.js";
import { mutatePending, ensureChangelist } from "../../../src/workspace/pending.js";
import { repoWorkspaceDir } from "../../../src/workspace/paths.js";
import { worktreeName } from "../../../src/git/head.js";

// Runs only under the production PAL (real git). The memory PAL pins autocrlf
// off and cannot exercise git's EOL/clean-smudge filters, which is the whole
// point of this guard.

// Full shelf restore under autocrlf is owned by
// test/component/shelf-restore-eol-scenario.test.ts. This contract only pins
// the real-git save path: after save, the worktree is pristine checkout form
// while the committed blob stays LF-normalized.
describe("sd shelf save under autocrlf", () => {
  it("after save, worktree matches checkout form while the committed blob stays LF", async () => {
    const r = new RealSdRepo({ seed: "plain" });
    writeLocalAutocrlf(r.cwd, "true");
    try {
      // autocrlf=true stores an LF blob while the correct working-tree form is
      // CRLF. Save must leave the worktree in checkout form, not raw blob bytes.
      const head = r.commit("f.txt", "line1\r\nline2\r\n", "seed");
      assert.equal(r.git(["cat-file", "-p", `${head}:f.txt`]).stdout, "line1\nline2\n");

      r.writeFile("f.txt", "line1 changed\r\nline2\r\n");
      await mutatePending(repoWorkspaceDir(r.cwd), worktreeName(r.cwd), (state) => {
        const cl = ensureChangelist(state, "wip-1");
        const abs = path.join(r.cwd, "f.txt");
        cl.files.push({
          workspacePath: abs,
          depotPath: workspaceToDepot(abs, r.cwd),
          action: "edit",
          type: "text",
          haveRev: "head",
          openedAt: new Date().toISOString(),
          auto: false,
        });
      });

      const save = await r.runSd(["shelf", "save", "wip-1"]);
      assert.equal(save.status, 0, `sd shelf save: ${save.stderr || save.stdout}`);
      assert.equal(r.readBytes("f.txt").toString("utf8"), "line1\r\nline2\r\n");
    } finally {
      r.destroy();
    }
  });
});
