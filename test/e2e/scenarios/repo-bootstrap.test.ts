import { fs } from "../../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

function assertOkEnvelope(out: { status: number; stdout: string; stderr: string }, command: string): Record<string, unknown> {
  assert.equal(out.status, 0, `${command} failed: ${out.stderr || out.stdout}`);
  const js = JSON.parse(out.stdout) as { ok?: boolean; command?: string; data?: Record<string, unknown> };
  assert.equal(js.ok, true, `${command} returned an error envelope: ${out.stdout}`);
  assert.equal(js.command, command);
  return js as Record<string, unknown>;
}

describe("repo bootstrap / memory mode", () => {
  it("sd init creates a repo workspace in an empty directory", { skip: skipAll }, async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-e2e-repo-bootstrap-"));
    const repo = new TestRepo();
    const emptyDir = path.join(tempRoot, "empty-repo");
    fs.mkdirSync(emptyDir, { recursive: true });

    try {
      const out = await repo.runSdIn(emptyDir, ["init"]);
      assertOkEnvelope(out, "init");
      assert.ok(fs.existsSync(path.join(emptyDir, ".sd")), "expected sd init to create a workspace dir");
    } finally {
      repo.destroy();
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("sd connect records origin and fetches a local bare MemoryPal remote", { skip: skipAll }, async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-e2e-repo-bootstrap-"));
    const repo = new TestRepo({ seed: [["README.md", "# demo\n", "seed"]] });
    const remoteDir = path.join(tempRoot, "remote.git");

    try {
      const initOut = await repo.runSd(["init"]);
      assertOkEnvelope(initOut, "init");

      const bareInit = repo.runGit(["init", "--bare", remoteDir]);
      assert.equal(bareInit.status, 0, `git init --bare failed: ${bareInit.stderr || bareInit.stdout}`);

      const connectOut = await repo.runSd(["connect", remoteDir]);
      const connectEnvelope = assertOkEnvelope(connectOut, "connect") as { data?: Record<string, unknown> };
      const data = connectEnvelope.data ?? {};
      assert.ok(
        data.origin !== undefined || data.remote !== undefined || data.remotes !== undefined,
        `expected connect to report origin information, got ${connectOut.stdout}`,
      );
    } finally {
      repo.destroy();
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("sd clone creates second working repos from the same local bare remote", { skip: skipAll }, async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-e2e-repo-bootstrap-"));
    const repo = new TestRepo({ seed: [["README.md", "# demo\n", "seed"]] });
    const remoteDir = path.join(tempRoot, "remote.git");
    const cloneADir = path.join(tempRoot, "clone-a");
    const cloneBDir = path.join(tempRoot, "clone-b");

    try {
      const initOut = await repo.runSd(["init"]);
      assertOkEnvelope(initOut, "init");

      const bareInit = repo.runGit(["init", "--bare", remoteDir]);
      assert.equal(bareInit.status, 0, `git init --bare failed: ${bareInit.stderr || bareInit.stdout}`);

      const cloneAOut = await repo.runSd(["clone", remoteDir, cloneADir]);
      assertOkEnvelope(cloneAOut, "clone");

      const cloneBOut = await repo.runSd(["clone", remoteDir, cloneBDir]);
      assertOkEnvelope(cloneBOut, "clone");

      assert.ok(fs.existsSync(path.join(cloneADir, ".sd")), "expected clone A workspace dir");
      assert.ok(fs.existsSync(path.join(cloneBDir, ".sd")), "expected clone B workspace dir");
      assert.notEqual(path.join(cloneADir, ".sd"), path.join(cloneBDir, ".sd"));
    } finally {
      repo.destroy();
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });
});
