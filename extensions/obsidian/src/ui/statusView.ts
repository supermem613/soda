import type { AutomationKind } from "../operations/coordinator.ts";
import type { PauseSnapshot } from "../operations/pauseState.ts";

export interface StatusSnapshot {
  outcome?: string;
  pause?: PauseSnapshot;
  /** @deprecated Use pause for the unified sync pause state. */
  nextSubmitAt?: number;
  nextSyncAt?: number;
  /** @deprecated Use pause for the unified sync pause state. */
  submitPause?: PauseSnapshot;
  /** @deprecated Use pause for the unified sync pause state. */
  syncPause?: PauseSnapshot;
}

export function formatRelativeDue(dueAt: number, now = Date.now()): string {
  const remaining = dueAt - now;
  if (remaining <= 0) return "now";
  return `in ${Math.ceil(remaining / 60_000)}m`;
}

export interface PresentedLine {
  label: string;
  action?: "Resume" | "Retry";
  tooltip?: string;
}

export interface PresentedStatus {
  submit: PresentedLine;
  sync: PresentedLine;
}

function presentLine(
  kind: AutomationKind,
  dueAt: number | undefined,
  pause: PauseSnapshot | undefined,
  now: number,
): PresentedLine {
  if (pause?.paused) {
    if (pause.source === "failure") {
      return {
        label: `${kind} blocked: ${pause.reason ?? "failure"}`,
        action: "Retry",
        ...(pause.detail === undefined ? {} : { tooltip: pause.detail }),
      };
    }
    return { label: `${kind} paused`, action: "Resume" };
  }
  return {
    label: dueAt === undefined ? `${kind} off` : `${kind} ${formatRelativeDue(dueAt, now)}`,
  };
}

export function presentStatus(
  status: StatusSnapshot,
  now = Date.now(),
): PresentedStatus {
  return {
    submit: presentLine(
      "submit",
      status.nextSubmitAt,
      status.submitPause,
      now,
    ),
    sync: presentLine(
      "sync",
      status.nextSyncAt,
      status.pause ?? status.syncPause,
      now,
    ),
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
    summary.textContent =
      `Soda · ${presented.submit.label} · ${presented.sync.label}`;
    this.root.title = status.outcome ?? "";
    this.root.append(summary);
    if (
      status.nextSyncAt !== undefined &&
      !(status.pause ?? status.syncPause)?.paused
    ) {
      summary.addEventListener("dblclick", () => this.pause("sync"));
    }
    this.addAction("submit", presented.submit);
    this.addAction("sync", presented.sync);
  }

  dispose(): void {
    this.root.remove();
  }

  private addAction(kind: AutomationKind, line: PresentedLine): void {
    if (!line.action) return;
    const button = this.document.createElement("button");
    button.type = "button";
    button.textContent = `${line.action} ${kind}`;
    if (line.tooltip !== undefined) button.title = line.tooltip;
    button.addEventListener("click", () => {
      if (line.action === "Retry") this.retry(kind);
      else this.resume(kind);
    });
    this.root.append(button);
  }
}
