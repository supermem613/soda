import type { SdClient, SdFailure, SdResult } from "../sd/types.ts";
import type { PauseState } from "./pauseState.ts";

export interface RunRequest {
  submit: boolean;
  sync: boolean;
  observeOnly: boolean;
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
  if (request.submit && !request.description.trim()) {
    return failed("submit blocked", {
      kind: "blocked",
      message: "A non-empty submit description is required.",
      detail: "",
    });
  }
  if (request.submit && pauseState.isPaused("submit")) {
    return { ok: false, outcome: "submit paused", wouldRun: [] };
  }
  if (!request.submit && request.sync && pauseState.isPaused("sync")) {
    return { ok: false, outcome: "sync paused", wouldRun: [] };
  }

  const status = await measured("status", () => client.status());
  if (!status.ok) {
    if (request.submit) pauseState.pause("submit", status.failure);
    if (request.sync) pauseState.pause("sync", status.failure);
    return failed("status failed", status.failure);
  }

  const hasWork = status.data.hasWorkToSubmit;
  const wouldRun = [
    ...(request.submit && hasWork ? ["submit"] : []),
    ...(request.sync ? ["sync"] : []),
  ];
  if (request.observeOnly) {
    return { ok: true, outcome: "observe only", wouldRun };
  }

  if (request.submit && hasWork) {
    if (options.isDisposed()) {
      return { ok: false, outcome: "disposed", wouldRun: [] };
    }
    const submitted = await measured("submit", () =>
      client.submit(request.description),
    );
    if (!submitted.ok) {
      pauseState.pause("submit", submitted.failure);
      return failed("submit failed", submitted.failure);
    }
  }

  if (request.sync) {
    if (options.isDisposed()) {
      return { ok: false, outcome: "disposed", wouldRun: [] };
    }
    const synced = await measured("sync", () => client.sync());
    if (!synced.ok) {
      pauseState.pause("sync", synced.failure);
      return failed("sync failed", synced.failure);
    }
    return { ok: true, outcome: "synced", wouldRun };
  }
  return {
    ok: true,
    outcome: hasWork && request.submit ? "submitted" : "nothing to submit",
    wouldRun,
  };
}
