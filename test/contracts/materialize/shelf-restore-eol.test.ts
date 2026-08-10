// AUDIT KEEP_REAL_GIT: shelf restore onto real checkout form under autocrlf
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";
import { workspaceToDepot } from "../../../src/domain/depotPath.js";
import { mutatePending, ensureChangelist } from "../../../src/workspace/pending.js";
import { repoWorkspaceDir } from "../../../src/workspace/paths.js";
import { worktreeName } from "../../../src/git/head.js";

// Runs only under the production PAL (real git). The memory PAL pins autocrlf
// off and cannot exercise git's EOL/clean-smudge filters, which is the whole
// point of this guard.

describe("sd shelf restore under autocrlf", () => {
  it("restores onto a pristine worktree file whose checkout form differs from the committed blob", async () => {
    const r = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      // autocrlf=true stores an LF blob while the correct working-tree form is
      // CRLF. The restore guard must compare the workspace against the checkout
      // form, not the raw blob, or every clean text file looks locally edited.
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
      assert.equal(save.status, 0, `setup: sd shelf save: ${save.stderr || save.stdout}`);
      assert.equal(r.readBytes("f.txt").toString("utf8"), "line1\r\nline2\r\n");
    } finally {
      r.destroy();
    }
  });
});
