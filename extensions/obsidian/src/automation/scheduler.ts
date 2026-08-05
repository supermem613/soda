import type { RunRequest, RunResult } from "../operations/coordinator.ts";
import type { AutomationState, SodaObsidianSettings } from "../settings.ts";

export type AutomationKind = "submit" | "sync";

export interface AutomationSchedulerOptions {
  settings(): SodaObsidianSettings;
  state(): AutomationState;
  isPaused(kind: AutomationKind): boolean;
  run(request: RunRequest): Promise<RunResult>;
  onStart?(request: RunRequest): void;
  onComplete?(
    request: RunRequest,
    result: RunResult,
    completedAt: number,
  ): Promise<void> | void;
  onError?(error: unknown): void;
  now?: () => number;
  setTimer?: (
    callback: () => Promise<void> | void,
    delayMs: number,
  ) => unknown;
  clearTimer?: (handle: unknown) => void;
}

export function createAutomationScheduler(
  options: AutomationSchedulerOptions,
) {
  const now = options.now ?? Date.now;
  const setTimer = options.setTimer ??
    ((callback, delayMs) => setTimeout(callback, delayMs));
  const clearTimer = options.clearTimer ??
    ((handle) => clearTimeout(handle as ReturnType<typeof setTimeout>));
  const startedAt = now();
  const lastAttempt: Partial<Record<AutomationKind, number>> = {};
  let timer: unknown;
  let running = false;
  let disposed = false;

  function intervalMs(kind: AutomationKind): number | undefined {
    const minutes = kind === "submit"
      ? options.settings().submitIntervalMinutes
      : options.settings().syncIntervalMinutes;
    return minutes > 0 ? minutes * 60_000 : undefined;
  }

  function lastSuccess(kind: AutomationKind): number | undefined {
    const state = options.state();
    return kind === "submit"
      ? state.lastSubmitSuccess
      : state.lastSyncSuccess;
  }

  function nextDueAt(kind: AutomationKind): number | undefined {
    const interval = intervalMs(kind);
    if (interval === undefined || options.isPaused(kind)) return undefined;
    const successDue = (lastSuccess(kind) ?? startedAt) + interval;
    const attemptedAt = lastAttempt[kind];
    return attemptedAt === undefined
      ? successDue
      : Math.max(successDue, attemptedAt + interval);
  }

  function clearScheduledTimer(): void {
    if (timer === undefined) return;
    clearTimer(timer);
    timer = undefined;
  }

  function schedule(): void {
    clearScheduledTimer();
    if (disposed || running) return;
    const dueTimes = (["submit", "sync"] as const)
      .map((kind) => nextDueAt(kind))
      .filter((value): value is number => value !== undefined);
    if (dueTimes.length === 0) return;
    const delayMs = Math.max(0, Math.min(...dueTimes) - now());
    timer = setTimer(tick, delayMs);
  }

  async function tick(): Promise<void> {
    timer = undefined;
    if (disposed || running) return;
    const currentTime = now();
    const submitDue = (nextDueAt("submit") ?? Infinity) <= currentTime;
    const syncDue = (nextDueAt("sync") ?? Infinity) <= currentTime;
    if (!submitDue && !syncDue) {
      schedule();
      return;
    }

    const request: RunRequest = {
      submit: submitDue,
      sync: syncDue,
      description: options.settings().submitDescription,
    };
    running = true;
    options.onStart?.(request);
    try {
      const result = await options.run(request);
      const completedAt = now();
      if (submitDue) lastAttempt.submit = completedAt;
      if (syncDue) lastAttempt.sync = completedAt;
      await options.onComplete?.(request, result, completedAt);
    } catch (error) {
      const completedAt = now();
      if (submitDue) lastAttempt.submit = completedAt;
      if (syncDue) lastAttempt.sync = completedAt;
      options.onError?.(error);
    } finally {
      running = false;
      schedule();
    }
  }

  return {
    start: schedule,
    reschedule: schedule,
    nextDueAt,
    dispose() {
      disposed = true;
      clearScheduledTimer();
    },
  };
}
