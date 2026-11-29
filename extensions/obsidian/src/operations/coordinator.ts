import type { SdClient, SdResult } from "../sd/types.ts";
import { diagnosticsReport, type CallMeasurement } from "./diagnostics.ts";
import { PauseState, type AutomationKind } from "./pauseState.ts";
import { runPipeline, type RunRequest, type RunResult } from "./pipeline.ts";

export interface CoordinatorOptions {
  client: SdClient;
  now?: () => number;
}

interface QueuedRequest extends RunRequest {
  forceSubmit: boolean;
  forceSync: boolean;
}

function toQueued(request: RunRequest): QueuedRequest {
  return {
    ...request,
    forceSubmit: request.force === true && request.submit,
    forceSync: request.force === true && request.sync,
  };
}

export function createCoordinator(options: CoordinatorOptions) {
  const pauseState = new PauseState();
  const now = options.now ?? (() => performance.now());
  const measurements: CallMeasurement[] = [];
  let inFlight: Promise<RunResult> | undefined;
  let activeRequest: QueuedRequest | undefined;
  let pendingRequest: QueuedRequest | undefined;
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

  function covers(active: QueuedRequest, incoming: QueuedRequest): boolean {
    return (!incoming.submit || active.submit) &&
      (!incoming.sync || active.sync) &&
      (!incoming.forceSubmit || active.forceSubmit) &&
      (!incoming.forceSync || active.forceSync) &&
      (!incoming.submit || active.description === incoming.description);
  }

  function merge(
    current: QueuedRequest | undefined,
    incoming: QueuedRequest,
  ): QueuedRequest {
    const forceSubmit = (current?.forceSubmit ?? false) || incoming.forceSubmit;
    const forceSync = (current?.forceSync ?? false) || incoming.forceSync;
    return {
      submit: (current?.submit ?? false) || incoming.submit,
      sync: (current?.sync ?? false) || incoming.sync,
      description: incoming.submit
        ? incoming.description
        : current?.description ?? incoming.description,
      forceSubmit,
      forceSync,
    };
  }

  function start(request: QueuedRequest): Promise<RunResult> {
    activeRequest = request;
    const current = runPipeline({
      client: options.client,
      pauseState,
      request,
      forceSubmit: request.forceSubmit,
      forceSync: request.forceSync,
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
    const queued = toQueued(request);
    if (!inFlight) return start(queued);
    if (activeRequest && covers(activeRequest, queued)) return inFlight;
    pendingRequest = merge(pendingRequest, queued);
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
