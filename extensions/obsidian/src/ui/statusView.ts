import type { AutomationKind } from "../operations/coordinator.ts";

export interface StatusSnapshot {
  outcome?: string;
  nextSubmitAt?: number;
  nextSyncAt?: number;
  submitPause?: string;
  syncPause?: string;
}

export function formatRelativeDue(dueAt: number, now = Date.now()): string {
  const remaining = dueAt - now;
  if (remaining <= 0) return "now";
  return `in ${Math.ceil(remaining / 60_000)}m`;
}

export class StatusView {
  private readonly root: HTMLElement;
  private readonly resume: (kind: AutomationKind) => void;

  constructor(
    root: HTMLElement,
    resume: (kind: AutomationKind) => void,
  ) {
    this.root = root;
    this.resume = resume;
  }

  render(status: StatusSnapshot): void {
    this.root.replaceChildren();
    const summary = document.createElement("span");
    const submit = this.scheduleText(
      "submit",
      status.nextSubmitAt,
      status.submitPause,
    );
    const sync = this.scheduleText("sync", status.nextSyncAt, status.syncPause);
    summary.textContent = `Soda · ${submit} · ${sync}`;
    this.root.title = status.outcome ?? "";
    this.root.append(summary);
    this.addPause("submit", status.submitPause);
    this.addPause("sync", status.syncPause);
  }

  dispose(): void {
    this.root.remove();
  }

  private addPause(kind: AutomationKind, reason?: string): void {
    if (!reason) return;
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = `Resume ${kind}`;
    button.title = reason;
    button.addEventListener("click", () => this.resume(kind));
    this.root.append(button);
  }

  private scheduleText(
    kind: AutomationKind,
    dueAt?: number,
    paused?: string,
  ): string {
    if (paused) return `${kind} paused`;
    return dueAt === undefined
      ? `${kind} off`
      : `${kind} ${formatRelativeDue(dueAt)}`;
  }
}
