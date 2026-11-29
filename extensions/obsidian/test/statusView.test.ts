import assert from "node:assert/strict";
import test from "node:test";
import * as statusUi from "../src/ui/statusView.ts";
import {
  formatRelativeDue,
  StatusView,
  type StatusActions,
} from "../src/ui/statusView.ts";

type Kind = "submit" | "sync";
type Pause = {
  paused: true;
  source: "user" | "failure";
  reason: string;
  detail?: string;
};
type Status = {
  nextSyncAt?: number;
  outcome?: string;
  pause?: Pause;
  running?: boolean;
};
type PresentedLine = {
  label: string;
  action?: "Resume sync" | "Retry sync";
};
type Presenter = (status: Status, now: number) => PresentedLine;

test("status due times stay compact and relative", () => {
  const now = 1_000_000;
  assert.equal(formatRelativeDue(now, now), "now");
  assert.equal(formatRelativeDue(now + 1, now), "in 1m");
  assert.equal(formatRelativeDue(now + 5 * 60_000, now), "in 5m");
});

function presenter(): Presenter {
  const candidate = (statusUi as unknown as Record<string, unknown>)
    .presentStatus;
  assert.equal(
    typeof candidate,
    "function",
    "Missing presenter export or no dblclick listener.",
  );
  return candidate as Presenter;
}

test("active status presents one sync countdown label with no action", () => {
  const now = 1_000_000;
  const view = presenter()({ nextSyncAt: now + 5 * 60_000 }, now);
  assert.deepEqual(view, { label: "Soda · sync in 5m" });
});

test("off status presents no action", () => {
  const view = presenter()({}, 1_000_000);
  assert.deepEqual(view, { label: "Soda · sync off" });
});

test("user-paused status presents Resume", () => {
  const view = presenter()({
    pause: { paused: true, source: "user", reason: "Paused by user." },
  }, 1_000_000);
  assert.deepEqual(view, {
    label: "Soda · sync paused",
    action: "Resume sync",
  });
});

test("failure-blocked status presents concise Retry", () => {
  const view = presenter()({
    pause: {
      paused: true,
      source: "failure",
      reason: "Conflict detected.",
    },
  }, 1_000_000);
  assert.deepEqual(view, {
    label: "Soda · sync blocked · Conflict detected.",
    action: "Retry sync",
  });
});

class StubElement {
  readonly tagName: string;
  type = "";
  textContent = "";
  title = "";
  children: StubElement[] = [];
  private readonly listeners = new Map<string, ((event: unknown) => void)[]>();

  constructor(tagName: string) {
    this.tagName = tagName;
  }

  replaceChildren(...children: StubElement[]): void {
    this.children = children;
  }

  append(child: StubElement): void {
    this.children.push(child);
  }

  addEventListener(type: string, listener: (event: unknown) => void): void {
    const listeners = this.listeners.get(type) ?? [];
    listeners.push(listener);
    this.listeners.set(type, listeners);
  }

  removeEventListener(type: string, listener: (event: unknown) => void): void {
    const listeners = this.listeners.get(type);
    if (!listeners) return;
    this.listeners.set(
      type,
      listeners.filter((registered) => registered !== listener),
    );
  }

  dispatch(type: string, event?: unknown): void {
    for (const listener of this.listeners.get(type) ?? []) listener(event);
  }

  remove(): void {}
}

function installDocument(): () => void {
  const previous = (globalThis as { document?: Document }).document;
  Object.defineProperty(globalThis, "document", {
    configurable: true,
    value: { createElement: (tag: string) => new StubElement(tag) },
  });
  return () => Object.defineProperty(globalThis, "document", {
    configurable: true,
    value: previous,
  });
}

test("double-clicking the active countdown pauses the unified sync", () => {
  const restoreDocument = installDocument();
  try {
    const root = new StubElement("root");
    const pauses: Kind[] = [];
    const resumes: Kind[] = [];
    const retries: Kind[] = [];
    const controls = Object.assign(
      ((kind: Kind) => resumes.push(kind)) as (kind: Kind) => void,
      {
        pause: (kind: Kind) => pauses.push(kind),
        resume: (kind: Kind) => resumes.push(kind),
        retry: (kind: Kind) => retries.push(kind),
      },
    );
    const view = new StatusView(
      root as unknown as HTMLElement,
      controls as never,
    );
    view.render({ nextSyncAt: 1_300_000 });
    root.children[0]?.dispatch("click");
    assert.deepEqual(pauses, []);
    root.children[0]?.dispatch("dblclick");
    assert.deepEqual(
      pauses,
      ["sync"],
      "Missing presenter export or no dblclick listener.",
    );

    view.render({
      pause: {
        paused: true,
        source: "user",
        reason: "Paused by user.",
      },
    });
    root.children[0]?.dispatch("dblclick");
    assert.deepEqual(pauses, ["sync"]);

    view.render({
      outcome: "Sync failed.",
      pause: {
        paused: true,
        source: "failure",
        reason: "Conflict detected.",
        detail: "The full conflict diagnostic.",
      },
    });
    assert.equal(root.children.length, 2);
    assert.equal(
      root.children[0]?.textContent,
      "Soda · sync blocked · Conflict detected.",
    );
    assert.equal(root.title, "The full conflict diagnostic.");
    const retry = root.children.find((child) =>
      child.textContent === "Retry sync"
    );
    assert.ok(retry, "Failure-blocked status must render Retry.");
    retry?.dispatch("click");
    assert.deepEqual(retries, ["sync"]);

    view.render({
      pause: {
        paused: true,
        source: "user",
        reason: "Paused by user.",
      },
    });
    const resume = root.children.find((child) =>
      child.textContent === "Resume sync"
    );
    assert.ok(resume, "User-paused status must render Resume.");
    resume?.dispatch("click");
    assert.deepEqual(resumes, ["sync"]);

    view.render({ outcome: "Sync is ready." });
    assert.equal(root.children.length, 1);
    assert.equal(root.children[0]?.textContent, "Soda · sync off");
    assert.equal(root.title, "Sync is ready.");
  } finally {
    restoreDocument();
  }
});

test("running status presents syncing indicator and periodic refresh updates countdown until disposed", () => {
  const restoreDocument = installDocument();
  try {
    let now = 1_000_000;
    const intervals = new Map<number, () => void>();
    let nextId = 1;
    let cleared = 0;

    assert.deepEqual(presenter()({ nextSyncAt: now, running: true }, now), {
      label: "Soda · syncing...",
    });

    const root = new StubElement("root");
    const actions: StatusActions = {
      pause: () => {},
      resume: () => {},
      retry: () => {},
      now: () => now,
      setInterval: (callback) => {
        const id = nextId++;
        intervals.set(id, callback);
        return id;
      },
      clearInterval: (handle) => {
        if (intervals.delete(handle as number)) cleared += 1;
      },
    };
    const view = new StatusView(root as unknown as HTMLElement, actions);

    view.render({ nextSyncAt: now + 3 * 60_000 });
    const summaryElement = root.children[0];
    assert.equal(summaryElement?.textContent, "Soda · sync in 3m");
    assert.equal(intervals.size, 1);

    now += 65_000;
    for (const tick of intervals.values()) tick();
    assert.equal(root.children[0], summaryElement);
    assert.equal(root.children[0]?.textContent, "Soda · sync in 2m");

    view.render({ nextSyncAt: now + 60_000, running: true });
    assert.equal(root.children[0]?.textContent, "Soda · syncing...");
    assert.equal(intervals.size, 0);

    view.render({ nextSyncAt: now + 5 * 60_000 });
    assert.equal(intervals.size, 1);
    view.dispose();
    assert.equal(intervals.size, 0);
    assert.ok(cleared >= 2);

    // Late renders from in-flight runs after disposal must not restart timers.
    view.render({ nextSyncAt: now + 5 * 60_000 });
    assert.equal(intervals.size, 0);
  } finally {
    restoreDocument();
  }
});

test("right-clicking status bar opens context menu once across repeated renders", () => {
  const restoreDocument = installDocument();
  try {
    const root = new StubElement("root");
    let prevented = 0;
    const menuEvents: unknown[] = [];
    const actions: StatusActions = {
      pause: () => {},
      resume: () => {},
      retry: () => {},
      openMenu: (event) => menuEvents.push(event),
    };
    const view = new StatusView(root as unknown as HTMLElement, actions);

    view.render({ nextSyncAt: 1_300_000 });
    view.render({ nextSyncAt: 1_360_000 });
    const fakeEvent = {
      preventDefault: () => {
        prevented += 1;
      },
    };
    root.dispatch("contextmenu", fakeEvent);
    assert.equal(prevented, 1);
    assert.deepEqual(menuEvents, [fakeEvent]);
    view.dispose();
  } finally {
    restoreDocument();
  }
});
