import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { runSidequestSetup } from "../../src/sidequest/setup.js";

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
