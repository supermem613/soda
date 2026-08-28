/**
 * Dual-consumer Live/watch session state for tdiff and vdiff.
 *
 * WHY: Live/stale/error chrome and generation-safe reload must share one state
 * machine so terminal and browser do not invent divergent refresh semantics.
 * Renderers own presentation; this module owns the phase transitions only.
 */

export type ReviewLivePhase = "idle" | "live" | "refreshing" | "stale" | "error";

export interface ReviewLiveSnapshot {
  enabled: boolean;
  phase: ReviewLivePhase;
  generation: number;
  lastSuccessAt?: number;
  error?: string;
}

export type ReviewLiveSubscriber = (snapshot: ReviewLiveSnapshot) => void;

export interface ReviewLiveSession {
  snapshot(): ReviewLiveSnapshot;
  subscribe(subscriber: ReviewLiveSubscriber): () => void;
  setEnabled(enabled: boolean): void;
  beginRefresh(): void;
  endRefreshOk(at?: number): void;
  endRefreshError(message: string): void;
  markStale(message?: string): void;
}

export function createReviewLiveSession(
  now: () => number = () => Date.now(),
): ReviewLiveSession {
  let enabled = false;
  let phase: ReviewLivePhase = "idle";
  let generation = 0;
  let lastSuccessAt: number | undefined;
  let error: string | undefined;
  const subscribers = new Set<ReviewLiveSubscriber>();

  const emit = (): void => {
    const snap = snapshot();
    for (const subscriber of subscribers) {
      subscriber(snap);
    }
  };

  const snapshot = (): ReviewLiveSnapshot => {
    const snap: ReviewLiveSnapshot = {
      enabled,
      phase,
      generation,
    };
    if (lastSuccessAt !== undefined) {
      snap.lastSuccessAt = lastSuccessAt;
    }
    if (error !== undefined) {
      snap.error = error;
    }
    return snap;
  };

  return {
    snapshot,
    subscribe(subscriber) {
      subscribers.add(subscriber);
      subscriber(snapshot());
      return () => {
        subscribers.delete(subscriber);
      };
    },
    setEnabled(next) {
      enabled = next;
      if (!next) {
        phase = "idle";
        error = undefined;
      } else if (phase === "idle" || phase === "error" || phase === "stale") {
        phase = "live";
        error = undefined;
      }
      emit();
    },
    beginRefresh() {
      phase = "refreshing";
      error = undefined;
      emit();
    },
    endRefreshOk(at = now()) {
      generation += 1;
      lastSuccessAt = at;
      error = undefined;
      phase = enabled ? "live" : "idle";
      emit();
    },
    endRefreshError(message) {
      error = message;
      phase = "error";
      emit();
    },
    markStale(message) {
      phase = "stale";
      error = message;
      emit();
    },
  };
}

export function formatReviewLiveStatus(snapshot: ReviewLiveSnapshot): string {
  if (!snapshot.enabled && snapshot.phase === "idle") {
    return "Live off";
  }
  if (snapshot.phase === "refreshing") {
    return "Live refreshing";
  }
  if (snapshot.phase === "stale") {
    return snapshot.error ? `Live stale: ${snapshot.error}` : "Live stale";
  }
  if (snapshot.phase === "error") {
    return snapshot.error ? `Live error: ${snapshot.error}` : "Live error";
  }
  if (snapshot.enabled) {
    return "Live";
  }
  return "Live off";
}
