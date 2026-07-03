// Global sidequests — the executable spec for running sidequest verbs from
// OUTSIDE any git repo.
//
// Sidequests are conceptually global: an agent should be able to list, locate,
// and abandon them from anywhere, not only from inside the repo that started
// them. They live in ONE registry at `~/.sd/sidequests.json`, default their
// worktrees to `~/.sd/sidequests/<name>`, and carry a `repoRoot` backlink so the
// global verbs can reach back into the origin repo. `start`/`finish` stay
// repo-bound; `list`/`path`/`abandon` run with no repo context required.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "../harness.js";

/** A throwaway directory guaranteed not to be inside any git repo. */
function nonRepoDir(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-elsewhere-")));
}

describe("sd sidequest — global, repo-free verbs", () => {
  it("defaults a started sidequest's worktree into the global ~/.sd/sidequests dir", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const start = await r.runSd(["sidequest", "start", "feat"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const rec = JSON.parse(start.stdout).data.find((d: { name?: string }) => d.name === "feat");
      const expected = path.join(r.home, ".sd", "sidequests", "feat");
      assert.equal(rec.path, expected, "the worktree lands under the global ~/.sd/sidequests root");
      assert.ok(fs.existsSync(expected), "the global sidequest worktree exists on disk");
      assert.ok(
        fs.existsSync(path.join(r.home, ".sd", "sidequests.json")),
        "the global registry is written under ~/.sd",
      );
    } finally {
      r.destroy();
    }
  });

  it("lists, locates, and abandons sidequests from outside any repo", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const elsewhere = nonRepoDir();
    try {
      const start = await r.runSd(["sidequest", "start", "feat"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = JSON.parse(start.stdout).data.find((d: { name?: string }) => d.name === "feat").path;

      // list from a directory that is not a git repo: it must succeed (no
      // notInRepo error) and surface the sidequest with its repoRoot backlink.
      const list = await r.runSdIn(elsewhere, ["sidequest", "list"]);
      assert.equal(list.status, 0, `list outside a repo failed: ${list.stderr || list.stdout}`);
      const listed = JSON.parse(list.stdout) as {
        ok: boolean;
        data: Array<{ name: string; path: string; repoRoot: string }>;
      };
      assert.ok(listed.ok, "list emits an ok envelope outside a repo");
      const entry = listed.data.find((d) => d.name === "feat");
      assert.ok(entry, "the sidequest is listed from outside any repo");
      assert.equal(entry!.repoRoot, r.cwd, "the listed entry backlinks to its origin repo root");

      // path from outside a repo resolves the worktree location.
      const loc = await r.runSdIn(elsewhere, ["sidequest", "path", "feat"]);
      assert.equal(loc.status, 0, `path outside a repo failed: ${loc.stderr || loc.stdout}`);
      assert.equal(JSON.parse(loc.stdout).data[0].path, sqPath, "path returns the worktree path from anywhere");

      // abandon from outside a repo removes the worktree and the registry entry.
      const abandon = await r.runSdIn(elsewhere, ["sidequest", "abandon", "feat"]);
      assert.equal(abandon.status, 0, `abandon outside a repo failed: ${abandon.stderr || abandon.stdout}`);
      assert.equal(JSON.parse(abandon.stdout).data[0].status, "abandoned", "abandon reports the abandoned status");
      assert.ok(!fs.existsSync(sqPath), "the abandoned worktree is gone from disk");

      const after = await r.runSdIn(elsewhere, ["sidequest", "list"]);
      assert.equal(after.status, 0, "list still succeeds outside a repo after abandon");
      assert.equal(
        JSON.parse(after.stdout).data.find((d: { name: string }) => d.name === "feat"),
        undefined,
        "the abandoned sidequest no longer appears",
      );
    } finally {
      r.destroy();
      fs.rmSync(elsewhere, { recursive: true, force: true });
    }
  });

  it("rejects a sidequest name already in use anywhere (global uniqueness)", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      assert.equal((await r.runSd(["sidequest", "start", "feat"])).status, 0, "first start with a fresh name succeeds");

      const dup = await r.runSd(["sidequest", "start", "feat"]);
      assert.notEqual(dup.status, 0, "a second start with the same name fails");
      const err = JSON.parse(dup.stdout) as { ok: boolean; error: string };
      assert.equal(err.ok, false, "the duplicate start emits an error envelope");
      assert.match(err.error, /already exists/, "the error explains the name is taken");
    } finally {
      r.destroy();
    }
  });

  it("abandon --owner reclaims only the matching owned sidequest from outside a repo", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const elsewhere = nonRepoDir();
    try {
      const aliceStart = await r.runSd(["sidequest", "start", "feat", "--owner", "alice"]);
      assert.equal(aliceStart.status, 0, `start for alice failed: ${aliceStart.stderr || aliceStart.stdout}`);
      const bobStart = await r.runSd(["sidequest", "start", "other", "--owner", "bob"]);
      assert.equal(bobStart.status, 0, `start for bob failed: ${bobStart.stderr || bobStart.stdout}`);

      const abandon = await r.runSdIn(elsewhere, ["sidequest", "abandon", "feat", "--owner", "alice"]);
      assert.equal(abandon.status, 0, `abandon --owner from outside a repo failed: ${abandon.stderr || abandon.stdout}`);

      const after = await r.runSdIn(elsewhere, ["sidequest", "list"]);
      assert.equal(after.status, 0, "list outside a repo still succeeds after owner-scoped abandon");
      const listed = JSON.parse(after.stdout) as { data: Array<{ name: string }> };
      assert.ok(!listed.data.some((d) => d.name === "feat"), "abandon --owner removes the matching owned sidequest");
      assert.ok(listed.data.some((d) => d.name === "other"), "abandon --owner leaves other owned sidequests intact");
    } finally {
      r.destroy();
      fs.rmSync(elsewhere, { recursive: true, force: true });
    }
  });
});
