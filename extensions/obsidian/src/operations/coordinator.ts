import type { SdClient, SdResult } from "../sd/types.ts";
import { diagnosticsReport, type CallMeasurement } from "./diagnostics.ts";
import { PauseState, type AutomationKind } from "./pauseState.ts";
import { runPipeline, type RunRequest, type RunResult } from "./pipeline.ts";

export interface CoordinatorOptions {
  client: SdClient;
  now?: () => number;
}

export function createCoordinator(options: CoordinatorOptions) {
  const pauseState = new PauseState();
  const now = options.now ?? (() => performance.now());
  const measurements: CallMeasurement[] = [];
  let inFlight: Promise<RunResult> | undefined;
  let activeRequest: RunRequest | undefined;
  let pendingRequest: RunRequest | undefined;
  let pendingPromise: Promise<RunResult> | undefined;
  let resolvePending: ((result: RunResult) => void) | undefined;
  let rejectPending: ((error: unknown) => void) | undefined;
  let disposed = false;

  async function measured<T>(
    name: string,
    call: () => Promise<SdResult<T>>,
  ): Promise<SdResult<T>> {
    const started = now();
    const result = await call();
    measurements.push({ name, durationMs: Math.max(0, now() - started) });
    return result;
  }

  function covers(active: RunRequest, incoming: RunRequest): boolean {
    return (!incoming.submit || active.submit) &&
      (!incoming.sync || active.sync) &&
      (!incoming.submit || active.description === incoming.description);
  }

  function merge(
    current: RunRequest | undefined,
    incoming: RunRequest,
  ): RunRequest {
    return {
      submit: (current?.submit ?? false) || incoming.submit,
      sync: (current?.sync ?? false) || incoming.sync,
      description: incoming.submit
        ? incoming.description
        : current?.description ?? incoming.description,
    };
  }

  function start(request: RunRequest): Promise<RunResult> {
    activeRequest = request;
    const current = runPipeline({
      client: options.client,
      pauseState,
      request,
      measured,
      isDisposed: () => disposed,
    });
    inFlight = current;
    void current.then(drain, drain);
    return current;
  }

  function drain(): void {
    inFlight = undefined;
    activeRequest = undefined;
    const request = pendingRequest;
    const resolve = resolvePending;
    const reject = rejectPending;
    pendingRequest = undefined;
    pendingPromise = undefined;
    resolvePending = undefined;
    rejectPending = undefined;
    if (!request || !resolve || !reject) return;
    void start(request).then(resolve, reject);
  }

  function runOnce(request: RunRequest): Promise<RunResult> {
    if (!inFlight) return start(request);
    if (activeRequest && covers(activeRequest, request)) return inFlight;
    pendingRequest = merge(pendingRequest, request);
    if (!pendingPromise) {
      pendingPromise = new Promise<RunResult>((resolve, reject) => {
        resolvePending = resolve;
        rejectPending = reject;
      });
    }
    return pendingPromise;
  }

  return {
    runOnce,
    pause: (kind?: AutomationKind) => pauseState.pause(kind),
    resume: (kind?: AutomationKind) => pauseState.resume(kind),
    isPaused: (kind?: AutomationKind) => pauseState.isPaused(kind),
    pauseSnapshot: (kind?: AutomationKind) => pauseState.snapshot(kind),
    pauseReason: (kind: AutomationKind) => pauseState.reason(kind),
    consumePauseTransition: (kind?: AutomationKind) => {
      const transition = pauseState.consumePauseTransition();
      if (!transition || !kind) return transition;
      return { ...transition, kind };
    },
    dispose: () => {
      disposed = true;
    },
    async diagnostics() {
      measurements.length = 0;
      const capability = await measured("capabilities", () =>
        options.client.checkCapabilities(),
      );
      const status = await measured("status", () => options.client.status());
      return diagnosticsReport(capability, status, measurements);
    },
  };
}

export type { AutomationKind, RunRequest, RunResult };
