import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { lookupBlobAt } from "../../../src/git/plumbing.js";
import { ensureRepoIdentity, repoIdentity } from "../../../src/workspace/repoIdentity.js";
import { initializeOrAdopt } from "../../../src/workspace/initialize.js";
import { materializeLinkedWorktreeAtCommitViaFs } from "../git/plain-seed.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

// sd sidequest finish folds the committed stream tip. Cleanliness compares each
// dirty path's clean-filtered hash to HEAD's blob OID (pathEqualsHead), so a
// worktree that differs from HEAD only in raw bytes but hashes back to the
// committed blob is clean. Finish propagates the committed blob, never raw
// worktree bytes. Production PAL so autocrlf filters are live.

/**
 * Pin RealSdRepo's isolated HOME (and related keys) for SETUP that writes the
 * global sidequest registry under that home. runSd already pins the same env.
 */
function withRepoHomeEnv(repo: RealSdRepo, fn: () => void | Promise<void>): Promise<void> {
  const pin: Record<string, string> = {
    HOME: repo.home,
    USERPROFILE: repo.home,
    LOCALAPPDATA: path.join(repo.home, "AppData", "Local"),
    GIT_CONFIG_GLOBAL: path.join(repo.home, ".gitconfig-empty"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
  };
  const saved = new Map<string, string | undefined>();
  for (const [k, v] of Object.entries(pin)) {
    saved.set(k, process.env[k]);
    process.env[k] = v;
  }
  return Promise.resolve()
    .then(fn)
    .finally(() => {
      for (const [k, v] of saved) {
        if (v === undefined) {
          delete process.env[k];
        } else {
          process.env[k] = v;
        }
      }
    });
}

/**
 * SETUP: active sidequest at tip without `sd sidequest start`.
 * Plants linked worktree + stream ref + streams.json + global registry entry.
 * conf.txt worktree bytes stay LF so pathEqualsHead still matches tipBlob under autocrlf.
 */
async function plantActiveFinishBlobSidequest(
  repo: RealSdRepo,
  externalRoot: string,
  name: string,
): Promise<void> {
  const meta = repo.finishBlobMeta;
  assert.ok(meta, "finish-blob seed exposes tip OIDs");
  const sqPath = path.join(externalRoot, name);

  await withRepoHomeEnv(repo, async () => {
    await initializeOrAdopt(repo.cwd);
    ensureRepoIdentity(repo.cwd);
    const baseSha = repo.headSha();

    materializeLinkedWorktreeAtCommitViaFs(repo.cwd, sqPath, meta.tipCommit);
    // LF worktree bytes for the tip path: status may see dirty; clean hash == tip blob.
    nodeFs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\nkeep\n");

    const streamRef = path.join(repo.cwd, ".git", "refs", "sd", "streams", name);
    nodeFs.mkdirSync(path.dirname(streamRef), { recursive: true });
    nodeFs.writeFileSync(streamRef, `${meta.tipCommit}\n`);

    const streamsPath = path.join(repo.cwd, ".sd", "streams.json");
    nodeFs.writeFileSync(
      streamsPath,
      `${JSON.stringify(
        {
          schemaVersion: 4,
          streams: {
            default: { name: "default", createdAt: "1970-01-01T00:00:00.000Z" },
            [name]: {
              name,
              createdAt: "1970-01-01T00:00:00.000Z",
              tip: meta.tipCommit,
            },
          },
          current: { main: "default", [name]: name },
          defaultBranch: "main",
        },
        null,
        2,
      )}\n`,
    );

    const registryDir = path.join(repo.home, ".sd");
    nodeFs.mkdirSync(registryDir, { recursive: true });
    nodeFs.writeFileSync(
      path.join(registryDir, "sidequests.json"),
      `${JSON.stringify(
        {
          version: 2,
          sidequests: {
            [name]: {
              name,
              path: sqPath,
              wtName: name,
              originWtName: "main",
              repoRoot: repo.cwd,
              repoIdentity: repoIdentity(repo.cwd),
              stream: name,
              originStream: "default",
              originRef: "refs/heads/main",
              baseSha,
              state: "active",
              createdAt: "1970-01-01T00:00:00.000Z",
              setup: "skipped",
            },
          },
        },
        null,
        2,
      )}\n`,
    );
  });
}

describe("sd sidequest finish propagates committed blobs, tolerating worktree drift", () => {
  it("folds the committed tip blob even when the sidequest worktree has spurious EOL drift", async () => {
    const r = new RealSdRepo({ seed: "finish-blob" });
    const meta = r.finishBlobMeta;
    assert.ok(meta, "finish-blob seed exposes tip OIDs");
    const root = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-finish-guarantee-")));
    try {
      await plantActiveFinishBlobSidequest(r, root, "feat");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(
        finish.status,
        0,
        `finish must tolerate a byte-drifted path that hashes back to HEAD: ${finish.stderr || finish.stdout}`,
      );

      // Loose HEAD tree lookup — no rev-parse BOUNDARY spawn after finish.
      const mergedOid = lookupBlobAt("HEAD", "conf.txt", r.cwd);
      assert.equal(mergedOid, meta.tipBlob, "finish propagates the committed tip blob, not worktree bytes");
    } finally {
      r.destroy();
      nodeFs.rmSync(root, { recursive: true, force: true });
    }
  });
});
