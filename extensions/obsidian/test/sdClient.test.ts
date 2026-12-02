// Recorded with sd 0.41.3:
// sd schema -s
// sd status -s
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  createSdClient,
  type ProcessCommand,
  type ProcessOutput,
  type ProcessRunner,
} from "../src/sd/client.ts";
import type { SdFailureKind, SdResult } from "../src/sd/types.ts";

const fixtures = path.join(
  path.dirname(fileURLToPath(import.meta.url)),
  "fixtures",
);
const schemaText = fs.readFileSync(path.join(fixtures, "sd-schema-summary.recorded.json"), "utf8");
const statusText = fs.readFileSync(path.join(fixtures, "sd-status-summary.recorded.json"), "utf8");

function queued(...outputs: ProcessOutput[]) {
  const commands: ProcessCommand[] = [];
  const runner: ProcessRunner = async (command) => {
    commands.push(command);
    const output = outputs.shift();
    assert.ok(output, "fake runner needs a queued output");
    return output;
  };
  return { commands, runner };
}

function output(stdout: string, status = 0): ProcessOutput {
  return { status, stdout, stderr: "" };
}

function expectFailure<T>(result: SdResult<T>) {
  assert.equal(result.ok, false);
  if (result.ok) throw new Error("expected failure");
  return result.failure;
}

test("sd client > capability preflight reports the CLI as usable for the recorded `sd schema -s` fixture", async () => {
  const fake = queued(output(schemaText), output(JSON.stringify({ ...JSON.parse(schemaText), schemaVersion: 3 })));
  const client = createSdClient({ cwd: process.cwd(), platform: "linux", runner: fake.runner });
  const usable = await client.checkCapabilities();
  assert.deepEqual(usable.ok && usable.data, { cliVersion: "0.41.3" });
  const skewed = expectFailure(await client.checkCapabilities());
  assert.equal(skewed.kind, "version");
  assert.match(skewed.message, /expected 2.*observed 3/i);
  const missing = JSON.parse(schemaText);
  missing.commandPaths = missing.commandPaths.filter((parts: string[]) => parts[0] !== "sync");
  const absent = expectFailure(await createSdClient({ cwd: process.cwd(), platform: "linux", runner: queued(output(JSON.stringify(missing))).runner }).checkCapabilities());
  assert.equal(absent.kind, "version");
  assert.match(absent.message, /sync/);
});

test("sd client rejects malformed and failed envelopes without trusting exit code", async () => {
  for (const raw of ["not json\nrest", "{}", JSON.stringify({ ok: false, schemaVersion: 2, error: { code: "OTHER", message: "failed" } })]) {
    const failure = expectFailure(await createSdClient({ cwd: process.cwd(), platform: "linux", runner: queued(output(raw)).runner }).status());
    const firstLine = raw.split(/\r?\n/, 1)[0] ?? "";
    assert.match(failure.detail, new RegExp(firstLine.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
});

test("sd client uses PATH on Windows even when an npm shim exists", async () => {
  const fake = queued(output(schemaText));
  await createSdClient({
    cwd: process.cwd(),
    platform: "win32",
    pathExists: () => true,
    runner: fake.runner,
  }).checkCapabilities();
  assert.deepEqual(fake.commands, [{
    executable: "sd",
    args: ["schema", "-s"],
    cwd: process.cwd(),
  }]);
});

test("sd client resolves Windows command shims and reports missing configured paths", async () => {
  const fake = queued(output(schemaText));
  const client = createSdClient({ cwd: process.cwd(), executable: "C:\\tools\\sd.cmd", platform: "win32", pathExists: () => true, runner: fake.runner });
  const result = await client.checkCapabilities();
  assert.equal(result.ok, true);
  assert.equal(fake.commands[0]?.executable.toLowerCase(), "cmd.exe");
  assert.match(result.diagnostics.executable, /sd\.cmd$/i);
  const missing = expectFailure(await createSdClient({ cwd: process.cwd(), executable: "C:\\missing\\sd.cmd", platform: "win32", pathExists: () => false, runner: queued().runner }).checkCapabilities());
  assert.equal(missing.kind, "setup");
  assert.match(missing.message, /full path.*terminal PATH/i);
});

test("sd client parses clean and dirty status summaries", async () => {
  const dirty = JSON.parse(statusText);
  dirty.data.summary.clean = false;
  dirty.data.summary.defaultOpened = 3;
  const client = createSdClient({ cwd: process.cwd(), platform: "linux", runner: queued(output(statusText), output(JSON.stringify(dirty))).runner });
  const clean = await client.status();
  assert.equal(clean.ok && clean.data.clean, true);
  assert.equal(clean.ok && clean.data.hasWorkToSubmit, false);
  const changed = await client.status();
  assert.equal(changed.ok && changed.data.defaultOpened, 3);
  assert.equal(changed.ok && changed.data.hasWorkToSubmit, true);
});

test("sd client > a dirty repository with no default-changelist content reports no work to submit", async () => {
  const base = JSON.parse(statusText);
  const status = async (summary: Record<string, unknown>) =>
    createSdClient({
      cwd: process.cwd(),
      platform: "linux",
      runner: queued(output(JSON.stringify({
        ...base,
        data: { summary: { ...base.data.summary, ...summary } },
      }))).runner,
    }).status();

  const dirtyNonDefault = await status({
    clean: false,
    opened: 1,
    defaultOpened: 0,
    changelists: 1,
    conflicts: 0,
  });
  assert.equal(dirtyNonDefault.ok && dirtyNonDefault.data.hasWorkToSubmit, false);

  const conflicted = await status({
    clean: false,
    opened: 1,
    defaultOpened: 0,
    changelists: 1,
    conflicts: 1,
  });
  assert.equal(conflicted.ok && conflicted.data.hasWorkToSubmit, false);

  const defaultContent = await status({
    clean: false,
    opened: 3,
    defaultOpened: 2,
    changelists: 2,
    conflicts: 0,
  });
  assert.equal(defaultContent.ok && defaultContent.data.hasWorkToSubmit, true);

  const clean = await status({});
  assert.equal(clean.ok && clean.data.hasWorkToSubmit, false);

  const blockedDefault = await status({
    clean: false,
    opened: 2,
    defaultOpened: 2,
    changelists: 1,
    blockedSubmit: ["default"],
  });
  assert.equal(blockedDefault.ok && blockedDefault.data.hasWorkToSubmit, false);

  const blockedNamed = await status({
    clean: false,
    opened: 2,
    defaultOpened: 2,
    changelists: 2,
    blockedSubmit: ["feature-x"],
  });
  assert.equal(blockedNamed.ok && blockedNamed.data.hasWorkToSubmit, true);
});

test("sd client shapes submit and sync and classifies actionable failures", async () => {
  const fake = queued(output(JSON.stringify({ ok: true, schemaVersion: 2, data: {} })), output(JSON.stringify({ ok: true, schemaVersion: 2, data: {} })));
  const client = createSdClient({ cwd: process.cwd(), platform: "linux", runner: fake.runner });
  assert.equal((await client.submit("dogfood checkpoint")).ok, true);
  assert.deepEqual(fake.commands[0]?.args, ["submit", "-d", "dogfood checkpoint"]);
  assert.equal((await client.sync()).ok, true);
  assert.deepEqual(fake.commands[1]?.args, ["sync"]);
  assert.equal(expectFailure(await client.submit("")).kind, "blocked");
  const failureCases: Array<[string, SdFailureKind]> = [
    ["merge conflict", "conflict"],
    ["workspace locked", "blocked"],
    [
      "//depot/.github/skills/example.md - has staged changes in the git index.",
      "blocked",
    ],
    [
      "soda: opened or modified files block remote synchronization: .obsidian/plugins/soda-for-obsidian/data.json",
      "blocked",
    ],
    [
      "soda: opened or modified files block remote synchronization: notes/conflict-resolution.md",
      "blocked",
    ],
    ["mystery", "unknown"],
  ];
  for (const [message, kind] of failureCases) {
    const failure = expectFailure(await createSdClient({ cwd: process.cwd(), platform: "linux", runner: queued(output(JSON.stringify({ ok: false, schemaVersion: 2, error: { message } }))).runner }).sync());
    assert.equal(failure.kind, kind);
    assert.ok(failure.message.length > 0);
    assert.doesNotMatch(failure.message, /\/\/depot\//);
  }
});

test("sd client classifies process spawn errors as setup failures", async () => {
  const spawnError = Object.assign(new Error("spawn sd ENOENT"), {
    code: "ENOENT",
  });
  const failure = expectFailure(
    await createSdClient({
      cwd: process.cwd(),
      platform: "win32",
      runner: queued({
        status: null,
        stdout: "",
        stderr: "",
        error: spawnError,
      }).runner,
    }).status(),
  );
  assert.equal(failure.kind, "setup");
  assert.match(failure.message, /ENOENT|cannot start|sd/i);

  const capabilityFailure = expectFailure(
    await createSdClient({
      cwd: process.cwd(),
      platform: "win32",
      runner: queued({
        status: null,
        stdout: "",
        stderr: "",
        error: spawnError,
      }).runner,
    }).checkCapabilities(),
  );
  assert.equal(capabilityFailure.kind, "setup");
  assert.match(capabilityFailure.message, /ENOENT|cannot start|sd/i);
});

test("sd client rejects cmd.exe breakout metacharacters for Windows batch wrappers", async () => {
  const { commandFor } = await import("../src/sd/resolveExecutable.ts");
  for (const wrapper of ["C:\\tools\\sd.cmd", "C:\\tools\\sd.bat"]) {
    const safe = commandFor({ path: wrapper, display: wrapper, platform: "win32" }, ["submit", "-d", "safe title"], process.cwd());
    assert.equal(safe.executable, "cmd.exe");
    for (const bad of ["foo\"&calc&", "%OS%", "line1\nline2"]) {
      assert.throws(
        () => commandFor({ path: wrapper, display: wrapper, platform: "win32" }, ["submit", "-d", bad], process.cwd()),
        /unsafe shell metacharacter/i,
      );
    }
  }
});
