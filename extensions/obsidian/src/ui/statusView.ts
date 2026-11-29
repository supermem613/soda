import type { AutomationKind } from "../operations/coordinator.ts";
import type { PauseSnapshot } from "../operations/pauseState.ts";

// formatRelativeDue rounds up to whole minutes, so refreshing every 30 seconds
// keeps the displayed minute within half a minute of each boundary without
// unnecessary DOM updates.
const COUNTDOWN_REFRESH_MS = 30_000;

export interface StatusSnapshot {
  outcome?: string;
  nextSyncAt?: number;
  pause?: PauseSnapshot;
  running?: boolean;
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
  if (status.running === true) {
    return { label: "Soda · syncing..." };
  }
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
  openMenu?(event: MouseEvent): void;
  document?: Document;
  now?: () => number;
  setInterval?: (callback: () => void, delayMs: number) => unknown;
  clearInterval?: (handle: unknown) => void;
}

type LegacyResume = ((kind: AutomationKind) => void) & Partial<StatusActions>;

function defaultStartInterval(callback: () => void, delayMs: number): unknown {
  const handle = setInterval(callback, delayMs);
  if (
    typeof handle === "object" &&
    handle !== null &&
    "unref" in handle &&
    typeof (handle as { unref?: unknown }).unref === "function"
  ) {
    (handle as { unref: () => void }).unref();
  }
  return handle;
}

export class StatusView {
  private readonly root: HTMLElement;
  private readonly document: Document;
  private readonly pause: (kind: AutomationKind) => void;
  private readonly resume: (kind: AutomationKind) => void;
  private readonly retry: (kind: AutomationKind) => void;
  private readonly openMenu?: (event: MouseEvent) => void;
  private readonly now: () => number;
  private readonly startInterval: (callback: () => void, delayMs: number) => unknown;
  private readonly stopInterval: (handle: unknown) => void;
  private readonly onContextMenu: (event: MouseEvent) => void;
  private disposed = false;
  private lastStatus?: StatusSnapshot;
  private summaryElement?: HTMLElement;
  private refreshTimer?: unknown;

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
      this.openMenu = actions.openMenu;
      this.document = documentRef ?? actions.document ?? document;
      this.now = actions.now ?? Date.now;
      this.startInterval = actions.setInterval ?? defaultStartInterval;
      this.stopInterval = actions.clearInterval ??
        ((handle) => clearInterval(handle as ReturnType<typeof setInterval>));
    } else {
      this.pause = actions.pause;
      this.resume = actions.resume;
      this.retry = actions.retry;
      this.openMenu = actions.openMenu;
      this.document = documentRef ?? actions.document ?? document;
      this.now = actions.now ?? Date.now;
      this.startInterval = actions.setInterval ?? defaultStartInterval;
      this.stopInterval = actions.clearInterval ??
        ((handle) => clearInterval(handle as ReturnType<typeof setInterval>));
    }
    this.onContextMenu = (event: MouseEvent) => {
      if (!this.openMenu) return;
      event.preventDefault();
      this.openMenu(event);
    };
    this.root.addEventListener("contextmenu", this.onContextMenu);
  }

  render(status: StatusSnapshot): void {
    if (this.disposed) return;
    this.lastStatus = status;
    this.renderSnapshot(status);
    this.syncRefreshTimer(status);
  }

  dispose(): void {
    this.disposed = true;
    this.clearRefreshTimer();
    this.lastStatus = undefined;
    this.summaryElement = undefined;
    this.root.removeEventListener("contextmenu", this.onContextMenu);
    this.root.remove();
  }

  private renderSnapshot(status: StatusSnapshot): void {
    this.root.replaceChildren();
    const presented = presentStatus(status, this.now());
    const summary = this.document.createElement("span");
    summary.textContent = presented.label;
    this.summaryElement = summary;
    this.root.title = status.pause?.detail ?? status.outcome ?? "";
    this.root.append(summary);
    if (
      status.nextSyncAt !== undefined &&
      !status.pause?.paused &&
      status.running !== true
    ) {
      summary.addEventListener("dblclick", () => this.pause("sync"));
    }
    this.addAction(presented);
  }

  private syncRefreshTimer(status: StatusSnapshot): void {
    const shouldTick =
      status.nextSyncAt !== undefined &&
      !status.pause?.paused &&
      status.running !== true;
    if (!shouldTick) {
      this.clearRefreshTimer();
      return;
    }
    if (this.refreshTimer !== undefined) return;
    this.refreshTimer = this.startInterval(() => {
      if (!this.lastStatus || !this.summaryElement) return;
      this.summaryElement.textContent = presentStatus(
        this.lastStatus,
        this.now(),
      ).label;
    }, COUNTDOWN_REFRESH_MS);
  }

  private clearRefreshTimer(): void {
    if (this.refreshTimer === undefined) return;
    this.stopInterval(this.refreshTimer);
    this.refreshTimer = undefined;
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
