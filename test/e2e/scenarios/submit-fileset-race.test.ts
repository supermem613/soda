// submit fileset race: a whole file submitted under one CL, concurrently moved
// to another CL between the commit and the pending cleanup, must not be left
// ghost-opened in its new CL. The cleanup prunes a whole-file submission from
// EVERY changelist by path identity; a split file keeps its sibling chunks.
//
// Deterministic via the submit barrier: the test freezes submit between the
// durable commit and the cleanup, drives the concurrent reopen, then releases.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

const sleep = (ms: number) => new Promise((res) => setTimeout(res, ms));
async function pollUntil(pred: () => boolean, timeoutMs: number): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (pred()) {
      return true;
    }
    await sleep(25);
  }
  return pred();
}

describe("submit does not leave a ghost-opened entry after a concurrent reopen", () => {
  it("prunes a whole-file submission from the CL it was moved into mid-submit", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "v1\n", "c1"]] });
    let release: (() => void) | null = null;
    try {
      // Open m.txt and promote it to a named CL so it is user-promised
      // (auto=false) and survives auto-discovery after the commit.
      await r.open("edit", ["m.txt"], { content: "v2\n" });
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl1", "m.txt"])).status, 0);
      const beforeHead = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const barrier = path.join(r.workspaceRepoDir(), ".submit-barrier");
      fs.writeFileSync(barrier, "");
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };

      const child = r.spawnSdRaw(["submit", "-c", "cl1", "-d", "commit m"]);

      // Wait until the commit landed: submit is now frozen at the barrier,
      // having advanced HEAD but not yet run the pending cleanup.
      const committed = await pollUntil(
        () => r.runGit(["rev-parse", "HEAD"]).stdout.trim() !== beforeHead,
        20_000,
      );
      assert.ok(committed, "submit committed and reached the barrier");

      // Concurrently move the just-committed file into a different CL.
      assert.equal((await r.runSd(["change", "cl2"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl2", "m.txt"])).status, 0);

      release();
      release = null;
      assert.ok(await pollUntil(() => child.exitCode !== null, 20_000), "submit finished");
      assert.equal(child.exitCode, 0, "submit exited cleanly");

      // The file is committed and must NOT be ghost-opened anywhere.
      assert.equal(r.runGit(["show", "HEAD:m.txt"]).stdout, "v2\n", "m.txt was committed");
      const opened = JSON.parse((await r.runSdRaw(["opened"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> };
      };
      const ghost = opened.data.changelists.flatMap((c) => c.files).find((f) => f.path === "m.txt");
      assert.ok(!ghost, `m.txt must not stay opened after submit: ${JSON.stringify(opened.data)}`);
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });

  it("prunes a split file whose chunks were ALL owned by the submitting CL", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "a\nb\nc\n", "c1"]] });
    let release: (() => void) | null = null;
    try {
      // Edit the whole file but assign every changed line to cl1 via chunk: the
      // file is "split" (has chunk ownership) yet cl1 owns all changes, so the
      // submit writes the full post-image to HEAD and the file is consumed.
      fs.writeFileSync(path.join(r.cwd, "m.txt"), "A\nB\nC\n");
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", "cl1", "m.txt:1-3"])).status, 0);
      const beforeHead = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const barrier = path.join(r.workspaceRepoDir(), ".submit-barrier");
      fs.writeFileSync(barrier, "");
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };
      const child = r.spawnSdRaw(["submit", "-c", "cl1", "-d", "commit all chunks"]);
      assert.ok(
        await pollUntil(() => r.runGit(["rev-parse", "HEAD"]).stdout.trim() !== beforeHead, 20_000),
        "submit committed and reached the barrier",
      );

      assert.equal((await r.runSd(["change", "cl2"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl2", "m.txt"])).status, 0);
      release();
      release = null;
      assert.ok(await pollUntil(() => child.exitCode !== null, 20_000), "submit finished");
      assert.equal(child.exitCode, 0, "submit exited cleanly");

      assert.equal(r.runGit(["show", "HEAD:m.txt"]).stdout, "A\nB\nC\n", "full post-image committed");
      const opened = JSON.parse((await r.runSdRaw(["opened"])).stdout) as { data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> } };
      assert.ok(
        !opened.data.changelists.flatMap((c) => c.files).find((f) => f.path === "m.txt"),
        `consumed file must not stay opened: ${JSON.stringify(opened.data)}`,
      );
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });

  it("keeps a file re-edited after the commit, not silently dropping new work", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "v1\n", "c1"]] });
    let release: (() => void) | null = null;
    try {
      await r.open("edit", ["m.txt"], { content: "v2\n" });
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl1", "m.txt"])).status, 0);
      const beforeHead = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const barrier = path.join(r.workspaceRepoDir(), ".submit-barrier");
      fs.writeFileSync(barrier, "");
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };
      const child = r.spawnSdRaw(["submit", "-c", "cl1", "-d", "commit v2"]);
      assert.ok(
        await pollUntil(() => r.runGit(["rev-parse", "HEAD"]).stdout.trim() !== beforeHead, 20_000),
        "submit committed and reached the barrier",
      );

      // Re-edit the file to NEW content and reopen it elsewhere: this is genuine
      // new pending work against the just-submitted HEAD and must survive.
      fs.writeFileSync(path.join(r.cwd, "m.txt"), "v3\n");
      assert.equal((await r.runSd(["change", "cl2"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl2", "m.txt"])).status, 0);
      release();
      release = null;
      assert.ok(await pollUntil(() => child.exitCode !== null, 20_000), "submit finished");
      assert.equal(child.exitCode, 0, "submit exited cleanly");

      const opened = JSON.parse((await r.runSdRaw(["opened"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> };
      };
      const entry = opened.data.changelists.flatMap((c) => c.files).find((f) => f.path === "m.txt");
      assert.ok(entry, "the re-edited file must stay opened (new work, not stale)");
      assert.equal(fs.readFileSync(path.join(r.cwd, "m.txt"), "utf8"), "v3\n", "new content preserved");
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });
});
