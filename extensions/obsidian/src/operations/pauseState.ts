import type { SdFailure } from "../sd/types.ts";

export type AutomationKind = "submit" | "sync";

export type PauseSource = "user" | "failure";

export interface PauseSnapshot {
  paused: boolean;
  source?: PauseSource;
  reason?: string;
  detail?: string;
  failure?: SdFailure;
}

export interface PauseTransition {
  source: "failure";
  reason: string;
  detail: string;
  failure: SdFailure;
}

export class PauseState {
  private state: PauseSnapshot = { paused: false };
  private transitionPending = false;

  pause(_kind?: AutomationKind): void {
    if (this.state.paused) return;
    this.state = {
      paused: true,
      source: "user",
      reason: "Paused by user.",
      detail: this.state.detail,
      failure: this.state.failure,
    };
  }

  pauseFailure(failure: SdFailure): boolean {
    if (
      !["setup", "version", "conflict", "blocked"].includes(failure.kind) ||
      this.state.paused
    ) return false;
    this.state = {
      paused: true,
      source: "failure",
      reason: failure.message,
      detail: failure.detail,
      failure,
    };
    this.transitionPending = true;
    return true;
  }

  resume(_kind?: AutomationKind): void {
    if (!this.state.paused) return;
    this.state = {
      ...this.state,
      paused: false,
      source: this.state.failure ? "failure" : undefined,
      reason: this.state.failure?.message,
      detail: this.state.failure?.detail,
    };
  }

  isPaused(_kind?: AutomationKind): boolean {
    return this.state.paused;
  }

  snapshot(_kind?: AutomationKind): PauseSnapshot {
    return {
      ...this.state,
      failure: this.state.failure
        ? { ...this.state.failure }
        : undefined,
    };
  }

  reason(kind?: AutomationKind): string | undefined {
    const snapshot = this.snapshot(kind);
    return snapshot.paused ? snapshot.reason : undefined;
  }

  consumePauseTransition(): PauseTransition | undefined {
    if (!this.transitionPending || !this.state.failure) return undefined;
    this.transitionPending = false;
    return {
      source: "failure",
      reason: this.state.failure.message,
      detail: this.state.failure.detail,
      failure: { ...this.state.failure },
    };
  }

  clearRetainedFailure(): void {
    if (this.state.paused || !this.state.failure) return;
    this.state = { paused: false };
  }

  hasPauseTransition(): boolean {
    return this.transitionPending;
  }

  failurePause(failure: SdFailure): boolean {
    return this.pauseFailure(failure);
  }

  pauseForFailure(failure: SdFailure): boolean {
    return this.pauseFailure(failure);
  }
}
