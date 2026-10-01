export const LOCK_STATES = [
  "waiting",
  "critical",
  "releasing",
  "completed",
] as const;

export type LockState = (typeof LOCK_STATES)[number];
export type ResultClass = "success" | "failure" | "cancelled";

interface HistoryEventBase {
  operationId: string;
  actor: string;
  sequence: number;
  time: number;
}

export interface InvocationEvent extends HistoryEventBase {
  kind: "invocation";
}

export interface StateObservationEvent extends HistoryEventBase {
  kind: "state";
  state: LockState;
}

export interface CompletionEvent extends HistoryEventBase {
  kind: "completion";
  resultClass: ResultClass;
}

export type HistoryEvent = InvocationEvent | StateObservationEvent | CompletionEvent;

interface InvocationInput {
  kind: "invocation";
  operationId: string;
  actor: string;
}

interface StateObservationInput {
  kind: "state";
  operationId: string;
  actor: string;
  state: LockState;
}

interface CompletionInput {
  kind: "completion";
  operationId: string;
  actor: string;
  resultClass: ResultClass;
}

type HistoryEventInput = InvocationInput | StateObservationInput | CompletionInput;

export interface CriticalSection {
  operationId: string;
  actor: string;
  enteredAt: number;
  leftAt: number;
}

export interface ValidatedHistory {
  finalState: "unlocked";
  completedOperationIds: readonly string[];
  criticalSections: readonly CriticalSection[];
}

type OperationPhase = "uninvoked" | LockState;

interface OperationProgress {
  actor?: string;
  phase: OperationPhase;
  completionCount: number;
  invocation?: InvocationEvent;
  criticalEntry?: StateObservationEvent;
}

interface LockStateTransitions {
  readonly uninvoked: readonly LockState[];
  readonly waiting: readonly LockState[];
  readonly critical: readonly LockState[];
  readonly releasing: readonly LockState[];
  readonly completed: readonly LockState[];
}

/**
 * The lock model is intentionally small and explicit:
 *
 *   uninvoked -> waiting -> critical -> releasing -> completed
 *
 * Repeated observations of the current state are allowed. A completion event
 * is the externally visible transition to completed; a critical operation may
 * omit the releasing observation when a caller cannot observe the release
 * boundary. The validator still requires the completion event.
 */
export const LOCK_STATE_TRANSITIONS: LockStateTransitions = {
  uninvoked: ["waiting"],
  waiting: ["waiting", "critical", "completed"],
  critical: ["critical", "releasing", "completed"],
  releasing: ["releasing", "completed"],
  completed: ["completed"],
};

export class ConcurrencyHistory {
  private readonly events: HistoryEvent[] = [];

  private nextSequence = 0;

  private lastTime = Number.NEGATIVE_INFINITY;

  public constructor(private readonly clock: () => number = Date.now) {}

  public recordInvocation(operationId: string, actor: string): void {
    this.record({
      kind: "invocation",
      operationId,
      actor,
    });
  }

  public recordState(operationId: string, actor: string, state: LockState): void {
    this.record({
      kind: "state",
      operationId,
      actor,
      state,
    });
  }

  public recordCompletion(operationId: string, actor: string, resultClass: ResultClass): void {
    this.record({
      kind: "completion",
      operationId,
      actor,
      resultClass,
    });
  }

  public snapshot(): readonly HistoryEvent[] {
    return this.events.map((event) => ({ ...event }));
  }

  private record(event: HistoryEventInput): void {
    const observedTime = this.clock();
    const time = Number.isFinite(observedTime)
      ? Math.max(observedTime, this.lastTime)
      : observedTime;
    this.lastTime = time;
    this.events.push({
      ...event,
      sequence: ++this.nextSequence,
      time,
    });
  }
}

function operationFor(
  progress: Map<string, OperationProgress>,
  operationId: string,
): OperationProgress {
  const existing = progress.get(operationId);
  if (existing) {
    return existing;
  }
  const created: OperationProgress = {
    phase: "uninvoked",
    completionCount: 0,
  };
  progress.set(operationId, created);
  return created;
}

function isLockState(value: string): value is LockState {
  // SAFETY: LOCK_STATES is the complete owner-defined runtime set of LockState values.
  return (LOCK_STATES as readonly string[]).includes(value);
}

function invariant(operationId: string, name: string, details: string): Error {
  return new Error(`operation ${operationId}: ${name} invariant violated; ${details}`);
}

export function validateConcurrencyHistory(
  events: readonly HistoryEvent[],
  expectedOperationIds: readonly string[],
): ValidatedHistory {
  if (expectedOperationIds.length === 0) {
    throw new Error("history model: eventual progress invariant violated; no operations are expected");
  }

  const progress = new Map<string, OperationProgress>();
  const expected = new Set(expectedOperationIds);
  const ordered = [...events].sort((left, right) => left.sequence - right.sequence);
  const criticalSections: CriticalSection[] = [];
  let activeCritical: { operationId: string; actor: string; enteredAt: number } | undefined;
  let previousSequence = 0;

  for (const event of ordered) {
    if (!Number.isSafeInteger(event.sequence) || event.sequence <= 0) {
      throw invariant(
        event.operationId,
        "event sequence",
        `sequence ${event.sequence} is not a positive integer`,
      );
    }
    if (event.sequence <= previousSequence) {
      throw invariant(
        event.operationId,
        "event ordering",
        `sequence ${event.sequence} is not after ${previousSequence}`,
      );
    }
    previousSequence = event.sequence;
    if (!Number.isFinite(event.time)) {
      throw invariant(event.operationId, "event timestamp", `time ${event.time} is not finite`);
    }
    if (!event.operationId) {
      throw new Error("operation <empty>: event identity invariant violated; operation id is empty");
    }
    if (!event.actor) {
      throw invariant(event.operationId, "actor identity", "actor is empty");
    }

    const operation = operationFor(progress, event.operationId);
    if (operation.actor && operation.actor !== event.actor) {
      throw invariant(
        event.operationId,
        "actor consistency",
        `actor changed from ${operation.actor} to ${event.actor}`,
      );
    }
    operation.actor ??= event.actor;

    if (event.kind === "invocation") {
      if (operation.invocation) {
        throw invariant(event.operationId, "state transition", "duplicate invocation");
      }
      operation.invocation = event;
      if (operation.completionCount > 0) {
        throw invariant(
          event.operationId,
          "completion-before-invocation",
          "a completion was recorded before invocation",
        );
      }
      operation.phase = "waiting";
      continue;
    }

    if (event.kind === "state") {
      if (!operation.invocation) {
        throw invariant(
          event.operationId,
          "state transition",
          `observed ${event.state} before invocation`,
        );
      }
      if (!isLockState(event.state)) {
        throw invariant(event.operationId, "state transition", `unknown state ${event.state}`);
      }
      if (event.time < operation.invocation.time) {
        throw invariant(
          event.operationId,
          "state ordering",
          `state ${event.state} was observed before invocation`,
        );
      }
      if (!LOCK_STATE_TRANSITIONS[operation.phase].includes(event.state)) {
        throw invariant(
          event.operationId,
          "state transition",
          `${operation.phase} cannot transition to ${event.state}`,
        );
      }

      if (event.state === "critical" && operation.phase !== "critical") {
        if (activeCritical && activeCritical.operationId !== event.operationId) {
          throw invariant(
            event.operationId,
            "overlapping exclusive critical sections",
            `entered at sequence ${event.sequence} while operation ${activeCritical.operationId} entered at sequence ${activeCritical.enteredAt}`,
          );
        }
        activeCritical = {
          operationId: event.operationId,
          actor: event.actor,
          enteredAt: event.sequence,
        };
        operation.criticalEntry = event;
      }
      if (event.state === "releasing" && operation.phase === "critical") {
        if (activeCritical?.operationId === event.operationId) {
          criticalSections.push({
            operationId: event.operationId,
            actor: event.actor,
            enteredAt: activeCritical.enteredAt,
            leftAt: event.sequence,
          });
          activeCritical = undefined;
        }
      }
      if (event.state === "completed" && operation.phase === "critical") {
        if (activeCritical?.operationId === event.operationId) {
          criticalSections.push({
            operationId: event.operationId,
            actor: event.actor,
            enteredAt: activeCritical.enteredAt,
            leftAt: event.sequence,
          });
          activeCritical = undefined;
        }
      }
      operation.phase = event.state;
      continue;
    }

    if (!operation.invocation) {
      throw invariant(
        event.operationId,
        "completion-before-invocation",
        "completion sequence precedes invocation",
      );
    }
    if (event.time < operation.invocation.time) {
      throw invariant(
        event.operationId,
        "completion-before-invocation",
        `completion time ${event.time} precedes invocation time ${operation.invocation.time}`,
      );
    }
    if (operation.completionCount > 0) {
      throw invariant(event.operationId, "duplicate completion", "more than one completion was recorded");
    }
    if (!event.resultClass) {
      throw invariant(event.operationId, "completion result", "result class is empty");
    }
    if (!LOCK_STATE_TRANSITIONS[operation.phase].includes("completed")) {
      throw invariant(
        event.operationId,
        "completion-order",
        `${operation.phase} cannot complete`,
      );
    }
    if (operation.phase === "critical" && activeCritical?.operationId === event.operationId) {
      criticalSections.push({
        operationId: event.operationId,
        actor: event.actor,
        enteredAt: activeCritical.enteredAt,
        leftAt: event.sequence,
      });
      activeCritical = undefined;
    }
    operation.completionCount = 1;
    operation.phase = "completed";
  }

  const missingCompletion = expectedOperationIds.filter(
    (operationId) => (progress.get(operationId)?.completionCount ?? 0) === 0,
  );
  if (missingCompletion.length > 0) {
    const operationId = missingCompletion[0];
    throw invariant(
      operationId,
      "missing completion",
      `eventual progress invariant violated; operation did not reach completed (${missingCompletion.join(", ")})`,
    );
  }

  for (const operationId of expectedOperationIds) {
    const operation = progress.get(operationId);
    if (!operation) {
      throw invariant(
        operationId,
        "eventual progress",
        "operation was never invoked",
      );
    }
    if (operation.phase !== "completed") {
      throw invariant(
        operationId,
        "eventual progress",
        `final state is ${operation.phase}, not completed`,
      );
    }
  }

  for (const operationId of progress.keys()) {
    if (!expected.has(operationId)) {
      throw invariant(
        operationId,
        "history model",
        "operation is not present in the explicit expected-operation model",
      );
    }
  }

  if (activeCritical) {
    throw invariant(
      activeCritical.operationId,
      "eventual progress",
      `critical section entered at sequence ${activeCritical.enteredAt} never reached release`,
    );
  }

  return {
    finalState: "unlocked",
    completedOperationIds: expectedOperationIds,
    criticalSections,
  };
}
