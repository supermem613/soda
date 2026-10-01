import { strict as assert } from "node:assert";
import { mkdtemp, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

import { withLock } from "../../src/workspace/locks.js";
import {
  ConcurrencyHistory,
  validateConcurrencyHistory,
} from "../helpers/concurrencyHistory.js";

function deferred<T>() {
  let resolvePromise!: (value: T) => void;
  const promise = new Promise<T>((resolve) => {
    resolvePromise = resolve;
  });
  return { promise, resolve: resolvePromise };
}

function rendezvous(parties: number) {
  let arrivals = 0;
  const gate = deferred<void>();
  return {
    arrive: () => {
      arrivals += 1;
      if (arrivals === parties) {
        gate.resolve(undefined);
      }
      return gate.promise;
    },
  };
}

test("withLock histories validate exclusive critical sections and eventual progress", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "lock-concurrency-history-"));
  const history = new ConcurrencyHistory();
  const invocationBarrier = rendezvous(2);
  const firstCritical = deferred<void>();
  const releaseCritical = deferred<void>();
  const activeActors = new Set<string>();
  let criticalEntries = 0;
  let maximumCriticalActors = 0;

  const runActor = async (operationId: string, actor: string): Promise<void> => {
    history.recordInvocation(operationId, actor);
    history.recordState(operationId, actor, "waiting");
    await invocationBarrier.arrive();

    try {
      await withLock(root, async () => {
        history.recordState(operationId, actor, "critical");
        activeActors.add(actor);
        criticalEntries += 1;
        maximumCriticalActors = Math.max(maximumCriticalActors, activeActors.size);
        if (criticalEntries === 1) {
          firstCritical.resolve(undefined);
        }

        try {
          await releaseCritical.promise;
        } finally {
          history.recordState(operationId, actor, "releasing");
          activeActors.delete(actor);
        }
      });
      history.recordCompletion(operationId, actor, "success");
    } catch (error) {
      history.recordCompletion(operationId, actor, "failure");
      throw error;
    }
  };

  try {
    const actors = Promise.all([
      runActor("operation-a", "actor-a"),
      runActor("operation-b", "actor-b"),
    ]);

    await firstCritical.promise;
    assert.equal(activeActors.size, 1, "one actor must own the critical section before release");
    releaseCritical.resolve(undefined);
    await actors;

    assert.equal(criticalEntries, 2, "both actors must eventually enter the critical section");
    assert.equal(maximumCriticalActors, 1, "exclusive critical sections must never overlap");

    const events = history.snapshot();
    const completions = events.filter((event) => event.kind === "completion");
    assert.equal(completions.length, 2, "both actors must record completion");

    const validated = validateConcurrencyHistory(events, [
      "operation-a",
      "operation-b",
    ]);
    assert.equal(validated.finalState, "unlocked");
    assert.equal(validated.completedOperationIds.length, 2);
    assert.equal(validated.criticalSections.length, 2);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("history validation names malformed concurrency invariants", () => {
  const overlapping = new ConcurrencyHistory(() => 10);
  overlapping.recordInvocation("overlap-a", "actor-a");
  overlapping.recordState("overlap-a", "actor-a", "critical");
  overlapping.recordInvocation("overlap-b", "actor-b");
  overlapping.recordState("overlap-b", "actor-b", "critical");
  assert.throws(
    () =>
      validateConcurrencyHistory(overlapping.snapshot(), [
        "overlap-a",
        "overlap-b",
      ]),
    /operation overlap-b: overlapping exclusive critical sections invariant violated/,
  );

  const invalidTransition = new ConcurrencyHistory(() => 20);
  invalidTransition.recordInvocation("invalid-transition", "actor");
  invalidTransition.recordCompletion("invalid-transition", "actor", "failure");
  invalidTransition.recordState("invalid-transition", "actor", "critical");
  assert.throws(
    () =>
      validateConcurrencyHistory(invalidTransition.snapshot(), [
        "invalid-transition",
      ]),
    /operation invalid-transition: state transition invariant violated/,
  );
});

test("history validation rejects completion-order, duplicate, missing, and progress failures", () => {
  const completionBeforeInvocation = new ConcurrencyHistory(() => 30);
  completionBeforeInvocation.recordCompletion("before-invocation", "actor", "success");
  assert.throws(
    () =>
      validateConcurrencyHistory(completionBeforeInvocation.snapshot(), [
        "before-invocation",
      ]),
    /operation before-invocation: completion-before-invocation invariant violated/,
  );

  const duplicateCompletion = new ConcurrencyHistory(() => 40);
  duplicateCompletion.recordInvocation("duplicate", "actor");
  duplicateCompletion.recordCompletion("duplicate", "actor", "success");
  duplicateCompletion.recordCompletion("duplicate", "actor", "success");
  assert.throws(
    () =>
      validateConcurrencyHistory(duplicateCompletion.snapshot(), ["duplicate"]),
    /operation duplicate: duplicate completion invariant violated/,
  );

  const missingCompletion = new ConcurrencyHistory(() => 50);
  missingCompletion.recordInvocation("unfinished", "actor");
  assert.throws(
    () =>
      validateConcurrencyHistory(missingCompletion.snapshot(), ["unfinished"]),
    /operation unfinished: missing completion invariant violated; eventual progress invariant violated/,
  );
});
