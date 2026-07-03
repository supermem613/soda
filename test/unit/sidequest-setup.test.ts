import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { runSidequestSetup } from "../../src/sidequest/setup.js";
import { setGitBackend } from "../../src/platform/proc.js";

function withBackend(status: number, fn: (calls: Array<{ tool: string; args: string[]; cwd: string }>) => void) {
  const calls: Array<{ tool: string; args: string[]; cwd: string }> = [];
  setGitBackend({
    run() {
      throw new Error("unused");
    },
    readHead() {
      return { sha: null, ref: null };
    },
    runSetup(tool, args, cwd) {
      calls.push({ tool, args, cwd });
      return { status, stdout: "", stderr: status === 0 ? "" : "boom" };
    },
  });
  try {
    fn(calls);
  } finally {
    setGitBackend(null);
  }
}

function withTempDir(fn: (dir: string) => void) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sqs-"));
  try {
    fn(dir);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

test("mode off skips and does not run setup", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), "{}\n");
    withBackend(0, (calls) => {
      const outcome = runSidequestSetup(dir, "off");
      assert.equal(outcome.status, "skipped");
      assert.equal(calls.length, 0);
    });
  });
});

test("mode auto skips when no project is detected", () => {
  withTempDir((dir) => {
    withBackend(0, (calls) => {
      const outcome = runSidequestSetup(dir, "auto");
      assert.equal(outcome.status, "skipped");
      assert.equal(calls.length, 0);
    });
  });
});

test("mode auto installs for a package.json project", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), "{}\n");
    withBackend(0, (calls) => {
      const outcome = runSidequestSetup(dir, "auto");
      assert.equal(outcome.status, "installed");
      assert.equal(outcome.manager, "npm");
      assert.equal(outcome.command, "npm install --no-audit --no-fund");
      assert.equal(calls.length, 1);
      assert.equal(calls[0].tool, "npm");
    });
  });
});

test("mode auto runs the packageManager field through corepack", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ packageManager: "yarn@4.1.0" }));
    withBackend(0, (calls) => {
      const outcome = runSidequestSetup(dir, "auto");
      assert.equal(outcome.status, "installed");
      assert.equal(outcome.manager, "yarn");
      assert.equal(outcome.command, "corepack yarn install --immutable");
      assert.equal(calls.length, 1);
      assert.equal(calls[0].tool, "corepack");
      assert.deepEqual(calls[0].args, ["yarn", "install", "--immutable"]);
    });
  });
});

test("mode auto skips rush projects with a hint", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "rush.json"), "{}\n");
    withBackend(0, (calls) => {
      const outcome = runSidequestSetup(dir, "auto");
      assert.equal(outcome.status, "skipped");
      assert.ok(outcome.hint);
      assert.equal(calls.length, 0);
    });
  });
});

test("mode auto reports failed setup without throwing", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), "{}\n");
    assert.doesNotThrow(() => {
      withBackend(1, (calls) => {
        const outcome = runSidequestSetup(dir, "auto");
        assert.equal(outcome.status, "failed");
        assert.ok(outcome.reason.length > 0);
        assert.equal(calls.length, 1);
      });
    });
  });
});

test("mode install fails when no project is detected", () => {
  withTempDir((dir) => {
    withBackend(0, () => {
      const outcome = runSidequestSetup(dir, "install");
      assert.equal(outcome.status, "failed");
      assert.match(outcome.reason, /project/i);
    });
  });
});

test("node warning is included for a mismatched .nvmrc major", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), "{}\n");
    const requestedMajor = Number(process.versions.node.split(".")[0]) === 18 ? "20" : "18";
    fs.writeFileSync(path.join(dir, ".nvmrc"), `${requestedMajor}\n`);
    withBackend(0, () => {
      const outcome = runSidequestSetup(dir, "auto");
      assert.ok(outcome.nodeWarning);
      assert.match(outcome.nodeWarning!, /node/i);
    });
  });
});
