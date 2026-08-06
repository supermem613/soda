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
  let lastAttempt: number | undefined;
  let timer: unknown;
  let running = false;
  let disposed = false;

  function intervalMs(): number | undefined {
    const minutes = options.settings().syncIntervalMinutes;
    return minutes > 0 ? minutes * 60_000 : undefined;
  }

  function nextDueAt(kind: AutomationKind): number | undefined {
    const interval = intervalMs();
    if (
      interval === undefined ||
      options.isPaused("submit") ||
      options.isPaused("sync")
    ) return undefined;
    const successDue = (options.state().lastSyncSuccess ?? startedAt) +
      interval;
    return lastAttempt === undefined
      ? successDue
      : Math.max(successDue, lastAttempt + interval);
  }

  function clearScheduledTimer(): void {
    if (timer === undefined) return;
    clearTimer(timer);
    timer = undefined;
  }

  function schedule(): void {
    clearScheduledTimer();
    if (disposed || running) return;
    const dueAt = nextDueAt("sync");
    if (dueAt === undefined) return;
    const delayMs = Math.max(0, dueAt - now());
    timer = setTimer(tick, delayMs);
  }

  async function tick(): Promise<void> {
    timer = undefined;
    if (disposed || running) return;
    const currentTime = now();
    const dueAt = nextDueAt("sync");
    if (dueAt === undefined || dueAt > currentTime) {
      schedule();
      return;
    }

    const request: RunRequest = {
      submit: true,
      sync: true,
      description: options.settings().submitDescription,
    };
    running = true;
    options.onStart?.(request);
    try {
      const result = await options.run(request);
      const completedAt = now();
      lastAttempt = completedAt;
      await options.onComplete?.(request, result, completedAt);
    } catch (error) {
      lastAttempt = now();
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
