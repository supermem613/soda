import assert from "node:assert/strict";
import test from "node:test";
import { createAutomationScheduler } from "../src/automation/scheduler.ts";
import type { RunRequest, RunResult } from "../src/operations/coordinator.ts";
import {
  DEFAULT_SETTINGS,
  type AutomationState,
  type SodaObsidianSettings,
} from "../src/settings.ts";

interface ScheduledTimer {
  callback: () => Promise<void> | void;
  delayMs: number;
}

function harness(options: {
  now?: number;
  settings?: Partial<SodaObsidianSettings>;
  state?: AutomationState;
  paused?: Array<"submit" | "sync">;
  result?: RunResult;
} = {}) {
  let currentTime = options.now ?? 0;
  let scheduled: ScheduledTimer | undefined;
  let cleared = 0;
  const settings = { ...DEFAULT_SETTINGS, ...options.settings };
  const state = { ...options.state };
  const paused = new Set(options.paused ?? []);
  const requests: RunRequest[] = [];
  const starts: RunRequest[] = [];
  const result = options.result ?? {
    ok: true,
    outcome: "done",
    wouldRun: [],
  };
  const scheduler = createAutomationScheduler({
    settings: () => settings,
    state: () => state,
    isPaused: (kind) => paused.has(kind),
    run: async (request) => {
      requests.push(request);
      return result;
    },
    onStart: (request) => starts.push(request),
    onComplete: (request, completed, completedAt) => {
      if (!completed.ok) return;
      if (request.sync) state.lastSyncSuccess = completedAt;
    },
    now: () => currentTime,
    setTimer: (callback, delayMs) => {
      scheduled = { callback, delayMs };
      return scheduled;
    },
    clearTimer: () => {
      cleared += 1;
      scheduled = undefined;
    },
  });

  return {
    scheduler,
    settings,
    state,
    requests,
    starts,
    paused,
    scheduled: () => scheduled,
    cleared: () => cleared,
    setNow(value: number) {
      currentTime = value;
    },
    async fire() {
      const timer = scheduled;
      assert.ok(timer, "expected a scheduled timer");
      scheduled = undefined;
      await timer.callback();
    },
  };
}

test("automation scheduler submits pending work on every periodic sync", async () => {
  const clock = harness();
  clock.scheduler.start();
  clock.setNow(clock.scheduled()!.delayMs);
  await clock.fire();
  assert.deepEqual(clock.requests[0], {
    submit: true,
    sync: true,
    description: DEFAULT_SETTINGS.submitDescription,
  });
});

test("automation scheduler runs one sync cadence whose every tick submits then syncs", async () => {
  const clock = harness();
  clock.scheduler.start();
  const intervalMs = DEFAULT_SETTINGS.syncIntervalMinutes * 60_000;
  assert.equal(clock.scheduled()?.delayMs, intervalMs);

  clock.setNow(intervalMs);
  await clock.fire();
  assert.deepEqual(clock.requests[0], {
    submit: true,
    sync: true,
    description: DEFAULT_SETTINGS.submitDescription,
  });
  assert.equal(clock.state.lastSyncSuccess, intervalMs);

  clock.setNow(intervalMs * 2);
  await clock.fire();
  assert.deepEqual(clock.requests[1], {
    submit: true,
    sync: true,
    description: DEFAULT_SETTINGS.submitDescription,
  });
  assert.equal(clock.state.lastSyncSuccess, intervalMs * 2);
});

test("automation scheduler catches up overdue unified work and stays idle while paused", async () => {
  const clock = harness({
    now: 20 * 60_000,
    state: {
      lastSyncSuccess: 18 * 60_000,
    },
  });
  clock.scheduler.start();
  assert.equal(
    clock.scheduled()?.delayMs,
    (18 + DEFAULT_SETTINGS.syncIntervalMinutes) * 60_000 - 20 * 60_000,
  );

  const overdue = harness({
    now: 20 * 60_000,
    state: { lastSyncSuccess: 0 },
  });
  overdue.scheduler.start();
  assert.equal(overdue.scheduled()?.delayMs, 0);
  await overdue.fire();
  assert.deepEqual(overdue.requests[0], {
    submit: true,
    sync: true,
    description: DEFAULT_SETTINGS.submitDescription,
  });

  const paused = harness({
    now: 10 * 60_000,
    state: { lastSyncSuccess: 0 },
    paused: ["submit", "sync"],
  });
  paused.scheduler.start();
  assert.equal(paused.scheduled(), undefined);
});

test("automation scheduler spaces failures, supports zero-disable, and clears timers on dispose", async () => {
  const disabled = harness({
    settings: { syncIntervalMinutes: 0 },
  });
  disabled.scheduler.start();
  assert.equal(disabled.scheduled(), undefined);

  const failed = harness({
    settings: { syncIntervalMinutes: 1 },
    result: {
      ok: false,
      outcome: "sync failed",
      wouldRun: [],
    },
  });
  failed.scheduler.start();
  assert.equal(failed.scheduled()?.delayMs, 60_000);
  failed.setNow(60_000);
  await failed.fire();
  assert.equal(failed.state.lastSyncSuccess, undefined);
  assert.equal(failed.scheduled()?.delayMs, 60_000);

  failed.scheduler.dispose();
  assert.equal(failed.scheduled(), undefined);
  assert.equal(failed.cleared(), 1);
});
