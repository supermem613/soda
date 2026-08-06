import type { AutomationKind } from "../operations/coordinator.ts";
import type { PauseSnapshot } from "../operations/pauseState.ts";

export interface StatusSnapshot {
  outcome?: string;
  nextSyncAt?: number;
  pause?: PauseSnapshot;
}

export function formatRelativeDue(dueAt: number, now = Date.now()): string {
  const remaining = dueAt - now;
  if (remaining <= 0) return "now";
  return `in ${Math.ceil(remaining / 60_000)}m`;
}

export interface PresentedLine {
  label: string;
  action?: "Resume sync" | "Retry sync";
}

export type PresentedStatus = PresentedLine;

export function presentStatus(
  status: StatusSnapshot,
  now = Date.now(),
): PresentedStatus {
  if (status.pause?.paused) {
    if (status.pause.source === "failure") {
      return {
        label: `Soda · sync blocked · ${status.pause.reason ?? "failure"}`,
        action: "Retry sync",
      };
    }
    return { label: "Soda · sync paused", action: "Resume sync" };
  }
  return {
    label:
      status.nextSyncAt === undefined
        ? "Soda · sync off"
        : `Soda · sync ${formatRelativeDue(status.nextSyncAt, now)}`,
  };
}

export interface StatusActions {
  pause(kind: AutomationKind): void;
  resume(kind: AutomationKind): void;
  retry(kind: AutomationKind): void;
  document?: Document;
}

type LegacyResume = ((kind: AutomationKind) => void) & Partial<StatusActions>;

export class StatusView {
  private readonly root: HTMLElement;
  private readonly document: Document;
  private readonly pause: (kind: AutomationKind) => void;
  private readonly resume: (kind: AutomationKind) => void;
  private readonly retry: (kind: AutomationKind) => void;

  constructor(
    root: HTMLElement,
    actions: StatusActions | LegacyResume,
    documentRef?: Document,
  ) {
    this.root = root;
    if (typeof actions === "function") {
      this.pause = actions.pause ?? (() => {});
      this.resume = actions.resume ?? actions;
      this.retry = actions.retry ?? this.resume;
      this.document = documentRef ?? actions.document ?? document;
    } else {
      this.pause = actions.pause;
      this.resume = actions.resume;
      this.retry = actions.retry;
      this.document = documentRef ?? actions.document ?? document;
    }
  }

  render(status: StatusSnapshot): void {
    this.root.replaceChildren();
    const presented = presentStatus(status);
    const summary = this.document.createElement("span");
    summary.textContent = presented.label;
    this.root.title = status.pause?.detail ?? status.outcome ?? "";
    this.root.append(summary);
    if (
      status.nextSyncAt !== undefined &&
      !status.pause?.paused
    ) {
      summary.addEventListener("dblclick", () => this.pause("sync"));
    }
    this.addAction(presented);
  }

  dispose(): void {
    this.root.remove();
  }

  private addAction(line: PresentedLine): void {
    if (!line.action) return;
    const button = this.document.createElement("button");
    button.type = "button";
    button.textContent = line.action;
    button.addEventListener("click", () => {
      if (line.action === "Retry sync") this.retry("sync");
      else this.resume("sync");
    });
    this.root.append(button);
  }
}
