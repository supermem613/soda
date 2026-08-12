import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { materializeAutocrlfPhantomSeed, materializeBareFromRepo, writeOriginRemote } from "../git/plain-seed.js";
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
    const advanceDir = path.join(scratchRoot, "advance");
    // Zero-git tip on main with conf.txt CRLF under autocrlf=true.
    const r = new RealSdRepo({ seed: "autocrlf-phantom" });
    // Run raw git in a scratch directory through the harness so this test never
    // spawns a subprocess itself, and fail loudly if any setup step errors.
    const mustGit = (cwd: string, args: string[]): void => {
      const res = r.gitIn(cwd, args);
      assert.equal(res.status, 0, `git ${args.join(" ")} failed in ${cwd}: ${res.stderr || res.stdout}`);
    };
    try {
      // Bare+origin from the seed tip without bare-init/remote-add SETUP.
      // Adopt while the tree is still clean so stream/origin bind before the
      // phantom is planted (prior dead-end: first sd after phantom only).
      // FS bare+origin drops bare-init and remote-add SETUP. Keep one sd push
      // so adopt binds stream/origin the same way as production (status-only
      // adopt left pull FF failing at worktree update).
      materializeBareFromRepo(r.cwd, remoteDir);
      writeOriginRemote(r.cwd, remoteDir);
      const seedPush = await r.runSd(["push"]);
      assert.equal(
        seedPush.status,
        0,
        `setup: seed push must bind origin on the clean tip: ${seedPush.stderr || seedPush.stdout}`,
      );

      // Advance origin by one commit that also touches conf.txt, so the local
      // branch is strictly behind and the incoming update rewrites the phantom
      // path. Drive this through a separate clone with autocrlf off so the
      // incoming blob is a clean LF add.
      nodeFs.mkdirSync(advanceDir, { recursive: true });
      materializeAutocrlfPhantomSeed(advanceDir);
      writeOriginRemote(advanceDir, remoteDir);
      nodeFs.appendFileSync(
        path.join(advanceDir, ".git", "config"),
        `\n[core]\n\tautocrlf = false\n[user]\n\tname = advance\n\temail = advance@soda.test\n`,
      );
      nodeFs.writeFileSync(path.join(advanceDir, "conf.txt"), "a\nb\nc\n");
      mustGit(advanceDir, ["commit", "-qam", "advance origin"]);
      mustGit(advanceDir, ["push", "-q", "origin", "main"]);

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

      assert.equal(
        r.git(["rev-parse", "HEAD"]).stdout.trim(),
        r.git(["rev-parse", "origin/main"]).stdout.trim(),
        "HEAD must advance to origin/main after the fast-forward",
      );
      assert.match(r.readBytes("conf.txt").toString("utf8"), /c/, "incoming line must be present after the fast-forward");
      assert.equal(r.porcelain("conf.txt"), "", "the fast-forward must leave a filter-clean worktree");
    } finally {
      r.destroy();
      nodeFs.rmSync(scratchRoot, { recursive: true, force: true });
    }
  });
});
