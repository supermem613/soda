import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { createCoordinator } from "../src/operations/coordinator.ts";
import { createSdClient } from "../src/sd/client.ts";
import { createFakeSdClient } from "./helpers/fakeSdClient.ts";

const request = {
  submit: true,
  sync: true,
  description: "dogfood checkpoint",
};

test("operations coordinator > when both submit and sync are due the recorded call sequence is exactly status, submit, sync", async () => {
  const fake = createFakeSdClient({ status: { clean: false, defaultOpened: 1 } });
  const result = await createCoordinator({ client: fake.client }).runOnce(request);
  assert.equal(result.ok, true);
  assert.deepEqual(fake.calls, ["status", "submit:dogfood checkpoint", "sync"]);

  const failed = createFakeSdClient({
    status: { clean: false, defaultOpened: 1 },
    submitFailure: { kind: "conflict", message: "merge conflict", detail: "" },
  });
  const blocked = await createCoordinator({ client: failed.client }).runOnce(request);
  assert.equal(blocked.ok, false);
  assert.deepEqual(failed.calls, ["status", "submit:dogfood checkpoint"]);
});

test("operations coordinator treats clean status as a successful no-op and rejects blank descriptions before any call", async () => {
  const clean = createFakeSdClient();
  const noOp = await createCoordinator({ client: clean.client }).runOnce({ ...request, sync: false });
  assert.equal(noOp.ok, true);
  assert.equal(noOp.outcome, "nothing to submit");
  assert.deepEqual(clean.calls, ["status"]);

  const blank = createFakeSdClient({ status: { clean: false, defaultOpened: 1 } });
  const rejected = await createCoordinator({ client: blank.client }).runOnce({ ...request, description: " " });
  assert.equal(rejected.ok, false);
  assert.deepEqual(blank.calls, []);
});

test("operations coordinator serializes and coalesces overlapping requests", async () => {
  const fake = createFakeSdClient({ status: { clean: false, defaultOpened: 1 }, holdSubmit: true });
  const coordinator = createCoordinator({ client: fake.client });
  const first = coordinator.runOnce(request);
  await fake.submitStarted;
  const second = coordinator.runOnce(request);
  fake.releaseSubmit();
  assert.deepEqual(await second, await first);
  assert.equal(fake.maxActiveMutations(), 1);
  assert.deepEqual(fake.calls, ["status", "submit:dogfood checkpoint", "sync"]);
});

test("operations coordinator queues distinct work that arrives during an active request", async () => {
  const fake = createFakeSdClient({
    status: { clean: false, defaultOpened: 1 },
    holdSubmit: true,
  });
  const coordinator = createCoordinator({ client: fake.client });
  const submitting = coordinator.runOnce({
    submit: true,
    sync: false,
    description: request.description,
  });
  await fake.submitStarted;
  const syncing = coordinator.runOnce({
    submit: false,
    sync: true,
    description: request.description,
  });
  fake.releaseSubmit();
  await submitting;
  await syncing;
  assert.deepEqual(fake.calls, [
    "status",
    "submit:dogfood checkpoint",
    "status",
    "sync",
  ]);
  assert.equal(fake.maxActiveMutations(), 1);
});

test("operations coordinator > a dirty repository with no default-changelist content is never submitted", async () => {
  const fixturePath = path.join(
    path.dirname(fileURLToPath(import.meta.url)),
    "fixtures",
    "sd-status-summary.recorded.json",
  );
  const base = JSON.parse(fs.readFileSync(fixturePath, "utf8"));

  const run = async (defaultOpened: number) => {
    const calls: string[][] = [];
    const status = JSON.stringify({
      ...base,
      data: {
        summary: {
          ...base.data.summary,
          clean: false,
          opened: defaultOpened || 1,
          defaultOpened,
          changelists: 1,
          conflicts: 0,
        },
      },
    });
    const success = JSON.stringify({ ok: true, schemaVersion: 2, data: {} });
    const client = createSdClient({
      cwd: process.cwd(),
      executable: process.execPath,
      platform: "linux",
      runner: async (command) => {
        calls.push(command.args);
        return {
          status: 0,
          stdout: command.args[0] === "status" ? status : success,
          stderr: "",
        };
      },
    });
    const result = await createCoordinator({ client }).runOnce(request);
    return { calls, result };
  };

  const dirtyNonDefault = await run(0);
  assert.deepEqual(dirtyNonDefault.calls, [["status", "--summary"], ["sync"]]);
  assert.equal(dirtyNonDefault.result.wouldRun.includes("submit"), false);

  const defaultContent = await run(2);
  assert.deepEqual(defaultContent.calls, [
    ["status", "--summary"],
    ["submit", "-d", "dogfood checkpoint"],
    ["sync"],
  ]);
});

test("operations coordinator stops follow-on mutations after disposal", async () => {
  const fake = createFakeSdClient({ status: { clean: false, defaultOpened: 1 }, holdSubmit: true });
  const coordinator = createCoordinator({ client: fake.client });
  const running = coordinator.runOnce(request);
  await fake.submitStarted;
  coordinator.dispose();
  fake.releaseSubmit();
  const result = await running;
  assert.equal(result.ok, false);
  assert.equal(result.outcome, "disposed");
  assert.deepEqual(fake.calls, ["status", "submit:dogfood checkpoint"]);
  assert.equal((await coordinator.runOnce(request)).outcome, "disposed");
});

test("operations coordinator pauses classified failures, permits selective sync, and resumes explicitly", async () => {
  const fake = createFakeSdClient({
    status: { clean: false, defaultOpened: 1 },
    submitFailure: { kind: "setup", message: "configure sd", detail: "" },
  });
  const coordinator = createCoordinator({ client: fake.client });
  await coordinator.runOnce({ ...request, sync: false });
  assert.equal(coordinator.isPaused("submit"), true);
  const calls = [...fake.calls];
  await coordinator.runOnce({ ...request, sync: false });
  assert.deepEqual(fake.calls, calls);
  await coordinator.runOnce({ ...request, submit: false, sync: true });
  assert.deepEqual(fake.calls.slice(-2), ["status", "sync"]);
  coordinator.resume("submit");
  assert.equal(coordinator.isPaused("submit"), false);
});

test("operations diagnostics report capability, status, executable, and non-negative durations without thresholds", async () => {
  const fake = createFakeSdClient();
  const report = await createCoordinator({ client: fake.client }).diagnostics();
  assert.equal(report.executable, "C:\\tools\\sd.cmd");
  assert.equal(report.cliVersion, "0.41.3");
  assert.equal(report.capabilityOk, true);
  assert.ok(report.status);
  assert.equal(report.status.clean, true);
  assert.ok(report.calls.every((call: { durationMs: number }) => call.durationMs >= 0));
  assert.equal("threshold" in report, false);
});
