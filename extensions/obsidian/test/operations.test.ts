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
  assert.deepEqual(dirtyNonDefault.calls, [["status", "-s"], ["sync"]]);
  assert.equal(dirtyNonDefault.result.wouldRun.includes("submit"), false);

  const defaultContent = await run(2);
  assert.deepEqual(defaultContent.calls, [
    ["status", "-s"],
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

test("operations coordinator reports each failure pause exactly once", async () => {
  const userFake = createFakeSdClient();
  const userCoordinator = createCoordinator({ client: userFake.client });
  assert.equal(
    typeof userCoordinator.pauseSnapshot,
    "function",
    "Missing consumePauseTransition or pauseSnapshot unified API.",
  );
  assert.equal(typeof userCoordinator.pause, "function", "Missing user pause API.");
  userCoordinator.pause("submit");
  const userPause = userCoordinator.pauseSnapshot("submit");
  assert.equal(userPause.paused, true);
  assert.equal(userPause.source, "user");
  const userBlocked = await userCoordinator.runOnce({ ...request, sync: false });
  assert.equal(userBlocked.outcome, "submit paused");
  assert.deepEqual(userFake.calls, []);
  userCoordinator.resume("submit");
  assert.equal(userCoordinator.isPaused("submit"), false);

  const fake = createFakeSdClient({
    status: { clean: false, defaultOpened: 1 },
    submitFailure: {
      kind: "setup",
      message: "configure sd",
      detail: "sd setup diagnostic with command output",
    },
  });
  const coordinator = createCoordinator({ client: fake.client });
  await coordinator.runOnce({ ...request, sync: false });
  const failurePause = coordinator.pauseSnapshot("submit");
  assert.equal(failurePause.paused, true);
  assert.equal(failurePause.source, "failure");
  assert.equal(failurePause.reason, "configure sd");
  assert.equal(failurePause.detail, "sd setup diagnostic with command output");
  assert.equal(coordinator.pauseReason("submit"), "configure sd");
  assert.equal(coordinator.isPaused("submit"), true);
  const calls = [...fake.calls];
  const blocked = await coordinator.runOnce({ ...request, sync: false });
  assert.equal(blocked.outcome, "submit paused");
  assert.deepEqual(fake.calls, calls);

  const unknownFake = createFakeSdClient({
    status: { clean: false, defaultOpened: 1 },
    submitFailure: {
      kind: "unknown",
      message: "unexpected submit failure",
      detail: "unclassified diagnostic",
    },
  });
  const unknownCoordinator = createCoordinator({ client: unknownFake.client });
  const unknown = await unknownCoordinator.runOnce({ ...request, sync: false });
  assert.equal(unknown.ok, false);
  assert.equal(unknownCoordinator.isPaused("submit"), false);
  const unknownPause = unknownCoordinator.pauseSnapshot("submit");
  assert.equal(unknownPause.paused, false);
  assert.notEqual(unknownPause.source, "failure");
});

test("operations coordinator consumes a pause transition exactly once and emits a new one after resume", async () => {
  const failure = {
    kind: "conflict" as const,
    message: "merge conflict",
    detail: "recorded conflict diagnostic",
  };
  const options: {
    status: { clean: boolean; defaultOpened: number };
    submitFailure: typeof failure | undefined;
  } = {
    status: { clean: false, defaultOpened: 1 },
    submitFailure: failure,
  };
  const fake = createFakeSdClient(options);
  const coordinator = createCoordinator({ client: fake.client });
  await coordinator.runOnce({ ...request, sync: false });

  assert.equal(
    typeof coordinator.consumePauseTransition,
    "function",
    "Missing consumePauseTransition or pauseSnapshot unified API.",
  );
  const first = coordinator.consumePauseTransition("submit");
  assert.ok(first);
  assert.equal(first.source, "failure");
  assert.equal(first.reason, "merge conflict");
  assert.equal(first.detail, "recorded conflict diagnostic");
  assert.equal(coordinator.consumePauseTransition("submit"), undefined);

  const blocked = await coordinator.runOnce({ ...request, sync: false });
  assert.equal(blocked.outcome, "submit paused");
  assert.equal(coordinator.consumePauseTransition("submit"), undefined);

  coordinator.resume("submit");
  await coordinator.runOnce({ ...request, sync: false });
  const second = coordinator.consumePauseTransition("submit");
  assert.ok(second);
  assert.equal(second.source, "failure");
  assert.notEqual(second, first);
  assert.equal(coordinator.consumePauseTransition("submit"), undefined);
});

test("operations coordinator retains failure details through status refresh and clears them after resume and a successful run", async () => {
  const failure = {
    kind: "setup" as const,
    message: "configure sd",
    detail: "full setup diagnostic",
  };
  const options: {
    status: { clean: boolean; defaultOpened: number };
    submitFailure: typeof failure | undefined;
  } = {
    status: { clean: false, defaultOpened: 1 },
    submitFailure: failure,
  };
  const fake = createFakeSdClient(options);
  const coordinator = createCoordinator({ client: fake.client });
  await coordinator.runOnce({ ...request, sync: false });
  const retained = coordinator.pauseSnapshot("submit");

  const refreshed = await coordinator.runOnce({
    submit: false,
    sync: false,
    description: request.description,
  });
  assert.equal(refreshed.ok, true);
  assert.deepEqual(coordinator.pauseSnapshot("submit"), retained);

  coordinator.resume("submit");
  assert.equal(coordinator.isPaused("submit"), false);
  assert.equal(coordinator.pauseSnapshot("submit").detail, "full setup diagnostic");

  options.submitFailure = undefined;
  const successful = await coordinator.runOnce({ ...request, sync: false });
  assert.equal(successful.ok, true);
  const cleared = coordinator.pauseSnapshot("submit");
  assert.equal(cleared.paused, false);
  assert.equal(cleared.reason, undefined);
  assert.equal(cleared.detail, undefined);
});

test("operations coordinator allows forced manual runs while preserving user pause and clearing failure pause on success", async () => {
  const userFake = createFakeSdClient({ status: { clean: false, defaultOpened: 1 } });
  const userCoordinator = createCoordinator({ client: userFake.client });
  userCoordinator.pause("sync");
  const forcedWhileUserPaused = await userCoordinator.runOnce({
    ...request,
    force: true,
  });
  assert.equal(forcedWhileUserPaused.ok, true);
  assert.deepEqual(userFake.calls, ["status", "submit:dogfood checkpoint", "sync"]);
  assert.equal(userCoordinator.isPaused("sync"), true);
  assert.equal(userCoordinator.pauseSnapshot("sync").source, "user");

  const options: {
    status: { clean: boolean; defaultOpened: number };
    syncFailure?: { kind: "blocked"; message: string; detail: string };
  } = {
    status: { clean: false, defaultOpened: 1 },
    syncFailure: {
      kind: "blocked",
      message: "opened files block sync",
      detail: "blocked detail",
    },
  };
  const failureFake = createFakeSdClient(options);
  const failureCoordinator = createCoordinator({ client: failureFake.client });
  const failed = await failureCoordinator.runOnce(request);
  assert.equal(failed.ok, false);
  assert.equal(failureCoordinator.pauseSnapshot("sync").source, "failure");

  options.syncFailure = undefined;
  const forcedRecovery = await failureCoordinator.runOnce({
    ...request,
    force: true,
  });
  assert.equal(forcedRecovery.ok, true);
  assert.equal(failureCoordinator.isPaused("sync"), false);
  assert.equal(failureCoordinator.pauseSnapshot("sync").reason, undefined);
});

test("operations coordinator keeps queued automatic sync paused when coalesced with forced submit-only run", async () => {
  const fake = createFakeSdClient({
    status: { clean: false, defaultOpened: 1 },
    holdSubmit: true,
  });
  const coordinator = createCoordinator({ client: fake.client });
  const active = coordinator.runOnce({
    submit: true,
    sync: false,
    description: request.description,
  });
  await fake.submitStarted;

  coordinator.pause("sync");
  const automatic = coordinator.runOnce(request);
  const forcedSubmit = coordinator.runOnce({
    submit: true,
    sync: false,
    description: request.description,
    force: true,
  });

  fake.releaseSubmit();
  await active;
  await Promise.all([automatic, forcedSubmit]);

  assert.deepEqual(fake.calls, [
    "status",
    "submit:dogfood checkpoint",
    "status",
    "submit:dogfood checkpoint",
  ]);
  assert.equal(coordinator.isPaused("sync"), true);
  assert.equal(coordinator.pauseSnapshot("sync").source, "user");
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
