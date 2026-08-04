import type { SdFailure } from "../sd/types.ts";

export type AutomationKind = "submit" | "sync";

export class PauseState {
  private readonly failures = new Map<AutomationKind, SdFailure>();

  pause(kind: AutomationKind, failure: SdFailure): void {
    if (["setup", "version", "conflict", "blocked"].includes(failure.kind)) {
      this.failures.set(kind, failure);
    }
  }

  resume(kind: AutomationKind): void {
    this.failures.delete(kind);
  }

  isPaused(kind: AutomationKind): boolean {
    return this.failures.has(kind);
  }

  reason(kind: AutomationKind): string | undefined {
    return this.failures.get(kind)?.message;
  }
}
