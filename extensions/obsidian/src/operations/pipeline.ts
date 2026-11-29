import type { SdClient, SdFailure, SdResult } from "../sd/types.ts";
import type { PauseState } from "./pauseState.ts";

export interface RunRequest {
  submit: boolean;
  sync: boolean;
  description: string;
  force?: boolean;
}

export interface RunResult {
  ok: boolean;
  outcome: string;
  wouldRun: string[];
  failure?: SdFailure;
}

interface PipelineOptions {
  client: SdClient;
  pauseState: PauseState;
  request: RunRequest;
  forceSubmit: boolean;
  forceSync: boolean;
  measured<T>(name: string, call: () => Promise<SdResult<T>>): Promise<SdResult<T>>;
  isDisposed(): boolean;
}

function failed(outcome: string, failure: SdFailure): RunResult {
  return { ok: false, outcome, wouldRun: [], failure };
}

function clearFailureState(pauseState: PauseState, force: boolean): void {
  if (force && pauseState.snapshot().source === "failure") {
    pauseState.resume();
  }
  pauseState.clearRetainedFailure();
}

export async function runPipeline(options: PipelineOptions): Promise<RunResult> {
  const { client, forceSubmit, forceSync, measured, pauseState, request } = options;
  if (options.isDisposed()) {
    return { ok: false, outcome: "disposed", wouldRun: [] };
  }
  const paused = pauseState.isPaused();
  const runSubmit = request.submit && (!paused || forceSubmit);
  const runSync = request.sync && (!paused || forceSync);
  if ((request.submit || request.sync) && !runSubmit && !runSync) {
    return {
      ok: false,
      outcome: request.submit ? "submit paused" : "sync paused",
      wouldRun: [],
    };
  }
  if (runSubmit && !request.description.trim()) {
    const failure = {
      kind: "blocked",
      message: "A non-empty submit description is required.",
      detail: "",
    } as const;
    pauseState.pauseFailure(failure);
    return failed("submit blocked", failure);
  }

  const status = await measured("status", () => client.status());
  if (!status.ok) {
    pauseState.pauseFailure(status.failure);
    return failed("status failed", status.failure);
  }

  const hasWork = status.data.hasWorkToSubmit;
  const wouldRun = [
    ...(runSubmit && hasWork ? ["submit"] : []),
    ...(runSync ? ["sync"] : []),
  ];

  if (runSubmit && hasWork) {
    if (options.isDisposed()) {
      return { ok: false, outcome: "disposed", wouldRun: [] };
    }
    const submitted = await measured("submit", () =>
      client.submit(request.description),
    );
    if (!submitted.ok) {
      pauseState.pauseFailure(submitted.failure);
      return failed("submit failed", submitted.failure);
    }
  }

  if (runSync) {
    if (options.isDisposed()) {
      return { ok: false, outcome: "disposed", wouldRun: [] };
    }
    const synced = await measured("sync", () => client.sync());
    if (!synced.ok) {
      pauseState.pauseFailure(synced.failure);
      return failed("sync failed", synced.failure);
    }
    clearFailureState(pauseState, forceSync);
    return { ok: true, outcome: "synced", wouldRun };
  }
  if (runSubmit) {
    clearFailureState(pauseState, forceSubmit);
  }
  return {
    ok: true,
    outcome: hasWork && runSubmit ? "submitted" : "nothing to submit",
    wouldRun,
  };
}
