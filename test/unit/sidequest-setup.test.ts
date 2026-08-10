import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { finishCheckTimeoutMs, runSidequestSetup } from "../../src/sidequest/setup.js";
import type { CommandResult, SetupTool } from "../../src/platform/proc.js";

function withTempDir(fn: (dir: string) => void) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sqs-"));
  try {
    fn(dir);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

function recordingSetup(calls: Array<{ tool: SetupTool; args: string[]; cwd: string }>) {
  return (tool: SetupTool, args: string[], cwd: string): CommandResult => {
    calls.push({ tool, args, cwd });
    return { status: 0, stdout: "", stderr: "" };
  };
}

test("performance finish checks get a longer timeout", () => {
  assert.equal(finishCheckTimeoutMs("npm", ["run", "perf-gate"]), 1_800_000);
  assert.equal(finishCheckTimeoutMs("npm", ["test"]), 600_000);
  assert.equal(finishCheckTimeoutMs("node", ["scripts/perf-gate.mjs"]), 600_000);
});

// Measured host evidence (2026-08-10): finishCheck npm run ci was killed at
// durationMs=600031 with status 124 / ETIMEDOUT, while the same machine still
// had a full npm run ci in progress past 20 minutes. Docs advertise npm run ci
// as the finishCheck example, but only perf-gate receives the 30-minute budget.
test("repository CI finish checks get the long timeout", () => {
  assert.equal(finishCheckTimeoutMs("npm", ["run", "ci"]), 1_800_000);
});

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
    const calls: Array<{ tool: SetupTool; args: string[]; cwd: string }> = [];
    const outcome = runSidequestSetup(dir, "auto", { sparse: true, sparsePaths: ["packages/a"], runSetup: recordingSetup(calls) });
    assert.equal(outcome.status, "installed");
    assert.equal(outcome.manager, "yarn");
    assert.equal(outcome.command, "corepack yarn workspaces focus packages/a");
    assert.deepEqual(calls, [{ tool: "corepack", args: ["yarn", "workspaces", "focus", "packages/a"], cwd: dir }]);
  });
});

test("sparse Yarn Berry workspace fails clearly when workspace-tools is unavailable", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ packageManager: "yarn@4.1.0" }));
    const calls: Array<{ tool: SetupTool; args: string[]; cwd: string }> = [];
    const outcome = runSidequestSetup(dir, "auto", { sparse: true, sparsePaths: ["packages/a"], runSetup: recordingSetup(calls) });
    assert.equal(outcome.status, "failed");
    assert.match(outcome.reason, /workspace-tools/i);
    assert.equal(outcome.command, "yarn workspaces focus packages/a");
    assert.deepEqual(calls, []);
  });
});

test("non-sparse Yarn Berry setup stays on full install", () => {
  withTempDir((dir) => {
    fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ packageManager: "yarn@4.1.0" }));
    const calls: Array<{ tool: SetupTool; args: string[]; cwd: string }> = [];
    const outcome = runSidequestSetup(dir, "auto", { sparse: false, sparsePaths: ["packages/a"], runSetup: recordingSetup(calls) });
    assert.equal(outcome.status, "installed");
    assert.equal(outcome.manager, "yarn");
    assert.equal(outcome.command, "corepack yarn install --immutable");
    assert.deepEqual(calls, [{ tool: "corepack", args: ["yarn", "install", "--immutable"], cwd: dir }]);
  });
});
