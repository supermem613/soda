import type { AutomationKind } from "../operations/coordinator.ts";

export interface StatusSnapshot {
  outcome?: string;
  lastSubmit?: string;
  lastSync?: string;
  nextSubmit?: string;
  nextSync?: string;
  submitPause?: string;
  syncPause?: string;
}

export class StatusView {
  constructor(
    private readonly root: HTMLElement,
    private readonly resume: (kind: AutomationKind) => void,
  ) {}

  render(status: StatusSnapshot): void {
    this.root.replaceChildren();
    const summary = document.createElement("span");
    summary.textContent = [
      status.outcome ?? "Soda is ready.",
      status.lastSubmit ? `Submit: ${status.lastSubmit}.` : "",
      status.lastSync ? `Sync: ${status.lastSync}.` : "",
      status.nextSubmit ? `Next submit: ${status.nextSubmit}.` : "",
      status.nextSync ? `Next sync: ${status.nextSync}.` : "",
    ]
      .filter(Boolean)
      .join(" ");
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
    button.textContent = `${kind} paused: ${reason} Resume`;
    button.addEventListener("click", () => this.resume(kind));
    this.root.append(button);
  }
}
