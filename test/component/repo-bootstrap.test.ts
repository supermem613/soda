import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";

function assertOkEnvelope(out: { status: number; stdout: string; stderr: string }, command: string): JsonObject {
  assert.equal(out.status, 0, `${command} failed: ${out.stderr || out.stdout}`);
  const js = /* SAFETY: asserted as { ok?: boolean; command?: string; data?: JsonObject }. */ JSON.parse(out.stdout) as { ok?: boolean; command?: string; data?: JsonObject };
  assert.equal(js.ok, true, `${command} returned an error envelope: ${out.stdout}`);
  assert.equal(js.command, command);
  return /* SAFETY: asserted as JsonObject. */ js as JsonObject;
}

describe("repo bootstrap / memory mode", () => {
  it("sd init creates a repo workspace in an empty directory", async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-repo-bootstrap-"));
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

  it("sd connect records origin and fetches a local bare MemoryPal remote", async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-repo-bootstrap-"));
    const repo = new TestRepo({ seed: [["README.md", "# demo\n", "seed"]] });
    const remoteDir = path.join(tempRoot, "remote.git");

    try {
      const initOut = await repo.runSd(["init"]);
      assertOkEnvelope(initOut, "init");

      const bareInit = repo.runGit(["init", "--bare", remoteDir]);
      assert.equal(bareInit.status, 0, `git init --bare failed: ${bareInit.stderr || bareInit.stdout}`);

      const connectOut = await repo.runSd(["connect", remoteDir]);
      const connectEnvelope = /* SAFETY: asserted as { data?: JsonObject }. */ assertOkEnvelope(connectOut, "connect") as { data?: JsonObject };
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

  it("sd clone derives the target directory when path is omitted", async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-repo-bootstrap-"));
    const repo = new TestRepo();
    const remoteDir = path.join(tempRoot, "dreaming.git");
    const derivedDir = path.join(tempRoot, "dreaming");

    try {
      const bareInit = repo.runGit(["init", "--bare", remoteDir]);
      assert.equal(bareInit.status, 0, `git init --bare failed: ${bareInit.stderr || bareInit.stdout}`);

      const cloneOut = await repo.runSdIn(tempRoot, ["clone", remoteDir]);
      assert.equal(cloneOut.status, 0, `expected clone to succeed when path is omitted, got: ${cloneOut.stderr || cloneOut.stdout}`);

      const envelope = /* SAFETY: asserted as { ok?: boolean; command?: string; data?: { repoRoot?: string } }. */ JSON.parse(cloneOut.stdout) as { ok?: boolean; command?: string; data?: { repoRoot?: string } };
      assert.equal(envelope.ok, true, `expected clone envelope to succeed, got: ${cloneOut.stdout}`);
      assert.equal(envelope.command, "clone");
      assert.equal(envelope.data?.repoRoot, derivedDir, `expected clone repoRoot to be ${derivedDir}, got: ${cloneOut.stdout}`);

      assert.ok(fs.existsSync(path.join(derivedDir, ".sd")), "expected clone to create a workspace dir");
      assert.ok(fs.existsSync(path.join(derivedDir, ".sd", "meta.json")), "expected clone to create workspace meta.json");
      assert.ok(fs.existsSync(path.join(derivedDir, ".sd", "repo-id")), "expected clone to create workspace repo-id");
    } finally {
      repo.destroy();
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("sd clone creates second working repos from the same local bare remote", async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-repo-bootstrap-"));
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
