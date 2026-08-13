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

/** SETUP: bind default stream to origin/main without `sd push`. */
function plantDefaultStreamBoundToOrigin(repo: RealSdRepo, tipSha: string): void {
  const streamsPath = path.join(repo.cwd, ".sd", "streams.json");
  nodeFs.writeFileSync(
    streamsPath,
    `${JSON.stringify(
      {
        schemaVersion: 4,
        streams: {
          default: {
            name: "default",
            createdAt: "1970-01-01T00:00:00.000Z",
            remote: "origin",
            remoteBranch: "main",
            lastPushedTip: tipSha,
          },
        },
        current: { main: "default" },
        defaultBranch: "main",
      },
      null,
      2,
    )}\n`,
  );
  const wtDir = path.join(repo.cwd, ".sd", "worktrees", "main");
  nodeFs.mkdirSync(path.join(wtDir, "carry-guard"), { recursive: true });
  nodeFs.writeFileSync(
    path.join(wtDir, "state.json"),
    `${JSON.stringify(
      {
        version: 1,
        lastKnownHEAD: tipSha,
        lastReconcileAt: "1970-01-01T00:00:00.000Z",
      },
      null,
      2,
    )}\n`,
  );
}

describe("reconcile fast-forward tolerates a phantom-dirty working-tree file", () => {
  it("sd pull fast-forwards past an autocrlf phantom the incoming commit also touches", async () => {
    const scratchRoot = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-phantom-ff-")));
    const remoteDir = path.join(scratchRoot, "remote.git");
    // Zero-git tip on main with conf.txt CRLF under autocrlf=true.
    const r = new RealSdRepo({ seed: "autocrlf-phantom" });
    try {
      // Bare+origin from the phantom tip without bare-init/remote-add SETUP.
      // FS bare+origin + stream bind replaces seed push. Adopt then plant so
      // initializeOrAdopt does not rewrite streams.json after the bind.
      // Advance objects are prebuilt; FS-move bare main so local stays behind.
      const advances = materializePhantomFfBare(remoteDir);
      writeOriginRemote(r.cwd, remoteDir);
      await r.adopt();
      plantDefaultStreamBoundToOrigin(r, advances.parent);
      writeBareMainRef(remoteDir, advances.advance);

      // Plant the autocrlf phantom: raw LF worktree bytes for an LF blob tip.
      // sd status clean + pull FF own the contract; skip BOUNDARY porcelain/diff.
      r.writeFile("conf.txt", "a\nb\n");
      assert.equal(r.readBytes("conf.txt").toString("utf8"), "a\nb\n", "precondition: planted LF phantom bytes");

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
