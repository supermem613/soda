import type { SdClient, SdFailure, SdResult } from "../sd/types.ts";
import type { PauseState } from "./pauseState.ts";

export interface RunRequest {
  submit: boolean;
  sync: boolean;
  description: string;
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
  measured<T>(name: string, call: () => Promise<SdResult<T>>): Promise<SdResult<T>>;
  isDisposed(): boolean;
}

function failed(outcome: string, failure: SdFailure): RunResult {
  return { ok: false, outcome, wouldRun: [], failure };
}

export async function runPipeline(options: PipelineOptions): Promise<RunResult> {
  const { client, measured, pauseState, request } = options;
  if (options.isDisposed()) {
    return { ok: false, outcome: "disposed", wouldRun: [] };
  }
  if ((request.submit || request.sync) && pauseState.isPaused()) {
    return {
      ok: false,
      outcome: request.submit ? "submit paused" : "sync paused",
      wouldRun: [],
    };
  }
  if (request.submit && !request.description.trim()) {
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
    ...(request.submit && hasWork ? ["submit"] : []),
    ...(request.sync ? ["sync"] : []),
  ];

  if (request.submit && hasWork) {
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

  if (request.sync) {
    if (options.isDisposed()) {
      return { ok: false, outcome: "disposed", wouldRun: [] };
    }
    const synced = await measured("sync", () => client.sync());
    if (!synced.ok) {
      pauseState.pauseFailure(synced.failure);
      return failed("sync failed", synced.failure);
    }
    pauseState.clearRetainedFailure();
    return { ok: true, outcome: "synced", wouldRun };
  }
  if (request.submit || request.sync) pauseState.clearRetainedFailure();
  return {
    ok: true,
    outcome: hasWork && request.submit ? "submitted" : "nothing to submit",
    wouldRun,
  };
}
