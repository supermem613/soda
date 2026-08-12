import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import {
  materializePhantomFfBare,
  writeBareMainRef,
  writeOriginRemote,
} from "../git/plain-seed.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract: a fast-forward must not be blocked by a phantom-dirty
// working-tree file. Under core.autocrlf=true a tracked file whose committed
// blob is LF-normalized but whose worktree bytes are raw LF is reported
// modified by `git status` while `git diff HEAD` is empty. soda already treats
// such a path as clean everywhere in its own model (status, opened files,
// auto-discovery via phantomEditPaths), so `sd status` reports a clean tree.
// The reconcile fast-forward, however, hands the update to native
// `git merge --ff-only`, which independently refuses to overwrite the
// phantom-dirty path. The result is `sd sync`/`sd pull` failing with
// "cannot fast-forward main to origin/main" on a tree soda considers clean,
// and `sd doctor fix` finding nothing to repair.
//
// This guard drives the exact shape: the local branch is behind origin, origin
// advanced the phantom-dirty path, and the only working-tree "change" is a
// content-identical phantom. The fast-forward must succeed and land the
// incoming content.

describe("reconcile fast-forward tolerates a phantom-dirty working-tree file", () => {
  it("sd pull fast-forwards past an autocrlf phantom the incoming commit also touches", async () => {
    const scratchRoot = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-phantom-ff-")));
    const remoteDir = path.join(scratchRoot, "remote.git");
    // Zero-git tip on main with conf.txt CRLF under autocrlf=true.
    const r = new RealSdRepo({ seed: "autocrlf-phantom" });
    try {
      // Bare+origin from the phantom tip without bare-init/remote-add SETUP.
      // Adopt while the tree is still clean so stream/origin bind before the
      // phantom is planted (prior dead-end: first sd after phantom only).
      // FS bare+origin drops bare-init and remote-add SETUP. Keep one sd push
      // so adopt binds stream/origin the same way as production (status-only
      // adopt left pull FF failing at worktree update). Advance objects are
      // prebuilt; FS-move bare main after push so local stays behind.
      const advances = materializePhantomFfBare(remoteDir);
      writeOriginRemote(r.cwd, remoteDir);
      const seedPush = await r.runSd(["push"]);
      assert.equal(
        seedPush.status,
        0,
        `setup: seed push must bind origin on the clean tip: ${seedPush.stderr || seedPush.stdout}`,
      );
      writeBareMainRef(remoteDir, advances.advance);

      // Make conf.txt phantom-dirty: write the raw LF blob form so git flags it
      // modified even though it is byte-identical to HEAD after filters.
      r.writeFile("conf.txt", "a\nb\n");
      assert.notEqual(r.porcelain("conf.txt"), "", "precondition: git must report the phantom path as modified");
      assert.equal(
        r.git(["diff", "--quiet", "HEAD", "--", "conf.txt"]).status,
        0,
        "precondition: the phantom path must have an empty diff against HEAD",
      );

      // soda's own model must already consider the tree clean.
      const status = await r.runSd(["status"]);
      assert.equal(status.status, 0, status.stderr || status.stdout);
      const summary = (JSON.parse(status.stdout) as { data?: { summary?: { clean?: boolean } } }).data?.summary;
      assert.equal(summary?.clean, true, "sd status must consider the phantom-dirty tree clean");

      // The fast-forward must succeed and land the incoming content.
      const pull = await r.runSd(["pull"]);
      assert.equal(pull.status, 0, `sd pull must fast-forward past the phantom: ${pull.stderr || pull.stdout}`);

      // advances.advance is the bare tip we published; no rev-parse BOUNDARY spawn.
      assert.equal(r.headSha(), advances.advance, "HEAD must advance to the published origin tip after the fast-forward");
      // Autocrlf smudge of the advance blob (a\\nb\\nc\\n) is CRLF worktree bytes.
      assert.equal(
        r.readBytes("conf.txt").toString("utf8"),
        "a\r\nb\r\nc\r\n",
        "the fast-forward must leave the smudged advance worktree bytes",
      );
    } finally {
      r.destroy();
      nodeFs.rmSync(scratchRoot, { recursive: true, force: true });
    }
  });
});
