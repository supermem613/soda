import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { runSidequestSetup } from "../../src/sidequest/setup.js";
import { setGitBackend } from "../../src/platform/proc.js";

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
    const outcome = runSidequestSetup(dir, "off");
    assert.equal(outcome.status, "skipped");
  });
});

test("mode auto skips when no project is detected", () => {
  withTempDir((dir) => {
    const outcome = runSidequestSetup(dir, "auto");
    assert.equal(outcome.status, "skipped");
  });
});

test("mode auto installs for a package.json project", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), "{}\n");
    const outcome = runSidequestSetup(dir, "auto");
    assert.equal(outcome.status, "installed");
    assert.equal(outcome.manager, "npm");
    assert.equal(outcome.command, "npm install --no-audit --no-fund");
  });
});

test("mode auto runs the packageManager field through corepack", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ packageManager: "yarn@4.1.0" }));
    const outcome = runSidequestSetup(dir, "auto");
    assert.equal(outcome.status, "installed");
    assert.equal(outcome.manager, "yarn");
    assert.equal(outcome.command, "corepack yarn install --immutable");
  });
});

test("mode auto skips rush projects with a hint", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "rush.json"), "{}\n");
    const outcome = runSidequestSetup(dir, "auto");
    assert.equal(outcome.status, "skipped");
    assert.ok(outcome.hint);
  });
});

test("mode install fails when no project is detected", () => {
  withTempDir((dir) => {
    const outcome = runSidequestSetup(dir, "install");
    assert.equal(outcome.status, "failed");
    assert.match(outcome.reason, /project/i);
  });
});

test("node warning is included for a mismatched .nvmrc major", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), "{}\n");
    const requestedMajor = Number(process.versions.node.split(".")[0]) === 18 ? "20" : "18";
    fs.writeFileSync(path.join(dir, ".nvmrc"), `${requestedMajor}\n`);
    const outcome = runSidequestSetup(dir, "auto");
    assert.ok(outcome.nodeWarning);
    assert.match(outcome.nodeWarning!, /node/i);
  });
});

test("sparse Yarn Berry workspace uses workspace focus when workspace-tools is available", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ packageManager: "yarn@4.1.0" }));
    fs.writeFileSync(path.join(dir, ".yarnrc.yml"), "plugins:\n  - .yarn/plugins/@yarnpkg/plugin-workspace-tools.cjs\n");
    fs.mkdirSync(path.join(dir, ".yarn", "plugins", "@yarnpkg"), { recursive: true });
    fs.writeFileSync(path.join(dir, ".yarn", "plugins", "@yarnpkg", "plugin-workspace-tools.cjs"), "module.exports = {};\n");
    const calls: Array<{ tool: string; args: string[]; cwd: string }> = [];
    setGitBackend({
      runSetup(tool: string, args: string[], cwd: string) {
        calls.push({ tool, args, cwd });
        return { status: 0, stdout: "", stderr: "" };
      },
    } as never);
    try {
      const outcome = runSidequestSetup(dir, "auto", { sparse: true, sparsePaths: ["packages/a"] });
      assert.equal(outcome.status, "installed");
      assert.equal(outcome.manager, "yarn");
      assert.equal(outcome.command, "corepack yarn workspaces focus packages/a");
      assert.deepEqual(calls, [{ tool: "corepack", args: ["yarn", "workspaces", "focus", "packages/a"], cwd: dir }]);
    } finally {
      setGitBackend(null);
    }
  });
});

test("sparse Yarn Berry workspace fails clearly when workspace-tools is unavailable", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ packageManager: "yarn@4.1.0" }));
    const calls: Array<{ tool: string; args: string[]; cwd: string }> = [];
    setGitBackend({
      runSetup(tool: string, args: string[], cwd: string) {
        calls.push({ tool, args, cwd });
        return { status: 0, stdout: "", stderr: "" };
      },
    } as never);
    try {
      const outcome = runSidequestSetup(dir, "auto", { sparse: true, sparsePaths: ["packages/a"] });
      assert.equal(outcome.status, "failed");
      assert.match(outcome.reason, /workspace-tools/i);
      assert.equal(outcome.command, "yarn workspaces focus packages/a");
      assert.deepEqual(calls, []);
    } finally {
      setGitBackend(null);
    }
  });
});

test("non-sparse Yarn Berry setup stays on full install", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ packageManager: "yarn@4.1.0" }));
    const calls: Array<{ tool: string; args: string[]; cwd: string }> = [];
    setGitBackend({
      runSetup(tool: string, args: string[], cwd: string) {
        calls.push({ tool, args, cwd });
        return { status: 0, stdout: "", stderr: "" };
      },
    } as never);
    try {
      const outcome = runSidequestSetup(dir, "auto", { sparse: false, sparsePaths: ["packages/a"] });
      assert.equal(outcome.status, "installed");
      assert.equal(outcome.manager, "yarn");
      assert.equal(outcome.command, "corepack yarn install --immutable");
      assert.deepEqual(calls, [{ tool: "corepack", args: ["yarn", "install", "--immutable"], cwd: dir }]);
    } finally {
      setGitBackend(null);
    }
  });
});
