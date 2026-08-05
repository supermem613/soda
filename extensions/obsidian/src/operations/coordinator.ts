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

  function runOnce(request: RunRequest): Promise<RunResult> {
    if (inFlight) return inFlight;
    const current = runPipeline({
      client: options.client,
      pauseState,
      request,
      measured,
      isDisposed: () => disposed,
    });
    inFlight = current;
    void current.finally(() => {
      if (inFlight === current) inFlight = undefined;
    });
    return current;
  }

  return {
    runOnce,
    resume: (kind: AutomationKind) => pauseState.resume(kind),
    isPaused: (kind: AutomationKind) => pauseState.isPaused(kind),
    pauseReason: (kind: AutomationKind) => pauseState.reason(kind),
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
