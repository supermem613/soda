import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable, supportsSubprocessInterop } from "../e2e/harness.js";

const skipAll = !distAvailable();
const skipSubprocessInterop = skipAll || !supportsSubprocessInterop()
  ? "subprocess-only interop coverage is not available in the no-subprocess harness"
  : false;

describe("submit is resilient to crashing between the commit and the pending cleanup", () => {
  it("self-heals a committed-but-uncleaned changelist on the next command", { skip: skipSubprocessInterop }, async () => {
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

      const child = r.spawnSdRaw(["submit", "-c", "cl1", "-d", "commit m"]);

      const committed = await pollUntil(
        () => r.runGit(["rev-parse", "HEAD"]).stdout.trim() !== beforeHead,
        20_000,
      );
      assert.ok(committed, "submit committed and reached the barrier");

      const wsLockDir = path.join(r.workspaceRepoDir(), ".lock.lock");
      assert.ok(
        await pollUntil(() => !fs.existsSync(wsLockDir), 20_000),
        "submit released the workspace lock and parked at the barrier",
      );

      child.kill("SIGKILL");
      assert.ok(
        await pollUntil(() => child.exitCode !== null || child.signalCode !== null, 20_000),
        "submit process ended",
      );
      release();
      release = null;

      const submitLock = path.join(r.workspaceWorktreeDir(), "submit-atomic", ".lock.lock");
      fs.rmSync(submitLock, { recursive: true, force: true });

      assert.equal(r.runGit(["show", "HEAD:m.txt"]).stdout, "v2\n", "m.txt was committed");
      const openedRes = await r.runSdRaw(["opened"]);
      assert.equal(
        openedRes.status,
        0,
        `sd opened must succeed after a crashed submit: status=${openedRes.status} stderr=${openedRes.stderr} stdout=${openedRes.stdout}`,
      );
      const opened = JSON.parse(openedRes.stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> };
      };
      const ghost = opened.data.changelists.flatMap((c) => c.files).find((f) => f.path === "m.txt");
      assert.ok(!ghost, `m.txt must not stay opened after a crashed submit: ${JSON.stringify(opened.data)}`);
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });
});

describe("submit does not leave a ghost-opened entry after a concurrent reopen", () => {
  it("prunes a whole-file submission from the CL it was moved into mid-submit", { skip: skipSubprocessInterop }, async () => {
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
      const child = r.spawnSdRaw(["submit", "-c", "cl1", "-d", "commit m"]);

      const committed = await pollUntil(
        () => r.runGit(["rev-parse", "HEAD"]).stdout.trim() !== beforeHead,
        20_000,
      );
      assert.ok(committed, "submit committed and reached the barrier");

      assert.equal((await r.runSd(["change", "cl2"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl2", "m.txt"])).status, 0);

      release();
      release = null;
      assert.ok(await pollUntil(() => child.exitCode !== null, 20_000), "submit finished");
      assert.equal(child.exitCode, 0, "submit exited cleanly");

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

  it("prunes a split file whose chunks were ALL owned by the submitting CL", { skip: skipSubprocessInterop }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "a\nb\nc\n", "c1"]] });
    let release: (() => void) | null = null;
    try {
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

  it("keeps a file re-edited after the commit, not silently dropping new work", { skip: skipSubprocessInterop }, async () => {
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
