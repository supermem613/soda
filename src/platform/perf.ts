import path from "node:path";
import { AsyncLocalStorage } from "node:async_hooks";
import { fs } from "./hostFs.js";
import type { JsonValue } from "../domain/json.js";
import { isObjectOrNull } from "../domain/runtime-type.js";

export interface PerfPayloadValue {
  [key: string]: JsonValue | undefined;
}

export interface PerfPhase {
  name: string;
  startMs: number;
  endMs: number;
  durationMs: number;
  payload?: unknown;
}

export interface PerfEvent {
  name: string;
  payload?: unknown;
}

export interface PerfRecorder {
  startSpan<TUnparsed>(name: string, payload?: TUnparsed): void;
  endSpan<TUnparsed>(name: string, payload?: TUnparsed): void;
  recordEvent<TUnparsed>(name: string, payload?: TUnparsed): void;
  toJSON(): { schemaVersion: 1; phases: PerfPhase[]; events: PerfEvent[] };
  writeReport(path?: string): string | undefined;
}

export interface CreatePerfSinkOptions {
  enabled?: boolean;
  reportPath?: string;
}

type PerfPayload =
  | PerfPayloadValue
  | readonly unknown[]
  | string
  | number
  | boolean
  | bigint
  | symbol
  | null
  | undefined;

interface PerfScope {
  recorder: PerfRecorder;
  active: boolean;
}

const perfStore = new AsyncLocalStorage<PerfScope>();
// The count gates the common disabled path without storing recorder identity.
// Scope-local activity still decides whether an inherited async resource may record.
let activePerfScopes = 0;

export function createPerfSink(options: CreatePerfSinkOptions = {}): PerfRecorder | undefined {
  if (!options.enabled) {
    return undefined;
  }
  return new PerfRecorderImpl(options.reportPath);
}

export function runWithPerf<T>(recorder: PerfRecorder, fn: () => T): T {
  const scope: PerfScope = { recorder, active: true };
  activePerfScopes += 1;
  const leaveScope = (): void => {
    scope.active = false;
    activePerfScopes -= 1;
  };

  try {
    const result = perfStore.run(scope, fn);
    if (result instanceof Promise) {
      // SAFETY: the promise resolves to the same T result while adding only scope cleanup.
      return result.then(
        (value) => {
          leaveScope();
          return value;
        },
        (error) => {
          leaveScope();
          throw error;
        },
      ) as T;
    }
    leaveScope();
    return result;
  } catch (error) {
    leaveScope();
    throw error;
  }
}

export function getActivePerf(): PerfRecorder | undefined {
  if (activePerfScopes === 0) {
    return undefined;
  }
  const scope = perfStore.getStore();
  return scope?.active ? scope.recorder : undefined;
}

type ToJSONResultContract = { schemaVersion: 1; phases: PerfPhase[]; events: PerfEvent[] };
class PerfRecorderImpl implements PerfRecorder {
  private readonly phases: PerfPhase[] = [];
  private readonly events: PerfEvent[] = [];
  private readonly activeSpans: Array<{ name: string; phase: PerfPhase }> = [];
  private readonly reportPath?: string;

  constructor(reportPath?: string) {
    this.reportPath = reportPath;
  }

  startSpan<TUnparsed>(name: string, payload?: TUnparsed): void {
    const phase: PerfPhase = {
      name,
      startMs: Date.now(),
      endMs: Date.now(),
      durationMs: 0,
      payload: normalizePayload(payload),
    };
    this.phases.push(phase);
    this.activeSpans.push({ name, phase });
  }

  endSpan<TUnparsed>(name: string, payload?: TUnparsed): void {
    for (let i = this.activeSpans.length - 1; i >= 0; i -= 1) {
      const active = this.activeSpans[i];
      if (active.name !== name) {
        continue;
      }
      const endMs = Date.now();
      active.phase.endMs = endMs;
      active.phase.durationMs = Math.max(0, endMs - active.phase.startMs);
      active.phase.payload = mergePayload(active.phase.payload, payload);
      this.activeSpans.splice(i, 1);
      return;
    }
    const endMs = Date.now();
    this.phases.push({
      name,
      startMs: endMs,
      endMs,
      durationMs: 0,
      payload: normalizePayload(payload),
    });
  }

  recordEvent<TUnparsed>(name: string, payload?: TUnparsed): void {
    const existing = this.events.find((event) => event.name === name);
    if (existing) {
      existing.payload = mergePayload(existing.payload, payload);
      return;
    }
    this.events.push({ name, payload: normalizePayload(payload) });
  }

  toJSON(): ToJSONResultContract {
    return {
      schemaVersion: 1,
      phases: this.phases.map((phase) => ({ ...phase, payload: clonePayload(phase.payload) })),
      events: this.events.map((event) => ({ ...event, payload: clonePayload(event.payload) })),
    };
  }

  writeReport(reportPath?: string): string | undefined {
    const targetPath = reportPath ?? this.reportPath;
    if (!targetPath) {
      return undefined;
    }
    const absolutePath = path.resolve(targetPath);
    fs.mkdirSync(path.dirname(absolutePath), { recursive: true });
    fs.writeFileSync(absolutePath, JSON.stringify(this.toJSON(), null, 2), "utf8");
    return absolutePath;
  }
}

function normalizePayload<TUnparsed>(payload: TUnparsed): PerfPayload {
  if (isPlainObject(payload)) {
    return /* SAFETY: asserted as PerfPayload. */ { ...payload } as PerfPayload;
  }
  if (Array.isArray(payload)) {
    return /* SAFETY: asserted as PerfPayload. */ [...payload] as PerfPayload;
  }
  return /* SAFETY: asserted as PerfPayload. */ payload as PerfPayload;
}

function clonePayload<TUnparsed>(payload: TUnparsed): PerfPayload {
  if (isPlainObject(payload)) {
    return /* SAFETY: asserted as PerfPayload. */ { ...payload } as PerfPayload;
  }
  if (Array.isArray(payload)) {
    return /* SAFETY: asserted as PerfPayload. */ [...payload] as PerfPayload;
  }
  return /* SAFETY: asserted as PerfPayload. */ payload as PerfPayload;
}

function mergePayload<TUnparsed, TUnparsed1>(existing: TUnparsed, incoming: TUnparsed1): PerfPayload {
  if (incoming === undefined) {
    return /* SAFETY: asserted as PerfPayload. */ existing as PerfPayload;
  }
  if (existing === undefined) {
    return normalizePayload(incoming);
  }
  if (isPlainObject(existing) && isPlainObject(incoming)) {
    const merged: PerfPayloadValue = { ...existing };
    for (const [key, value] of Object.entries(incoming)) {
      merged[key] = value;
    }
    return merged;
  }
  return normalizePayload(incoming);
}

function isPlainObject<TUnparsed>(value: TUnparsed): value is TUnparsed & PerfPayloadValue {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}
