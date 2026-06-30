import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

interface PromptExtensionRecord {
 text: string;
 hasLocalChanges: string;
 colorStatus: string;
 syncStatus: string;
}

interface PromptView {
 stream?: string;
 branch: string;
 added: number;
 changed: number;
 deleted: number;
 changelists: number;
 defaultOpened: number;
 conflicts: number;
 shelves: number;
 ahead: number;
 behind: number;
}

function createPromptExtensionRecord(): PromptExtensionRecord {
  return {
    text: "",
    hasLocalChanges: "",
    colorStatus: "",
    syncStatus: "",
  };
}

function formatPromptText(view: PromptView): string {
  const branchGlyph = String.fromCodePoint(0x2387);
  const aheadGlyph = String.fromCodePoint(0x2191);
  const behindGlyph = String.fromCodePoint(0x2193);
  const name = view.stream && view.stream !== "default"
    ? view.stream
    : `${branchGlyph} ${view.branch}`;
  const parts = [name];

  if (view.added > 0) {
    parts.push(`+${view.added}`);
  }
  if (view.changed > 0) {
    parts.push(`~${view.changed}`);
  }
  if (view.deleted > 0) {
    parts.push(`-${view.deleted}`);
  }
  if (view.changelists > 1) {
    parts.push(`cl:${view.changelists}`);
  }
  if (view.defaultOpened > 0 && view.changelists > 1) {
    parts.push(`?${view.defaultOpened}`);
  }
  if (view.conflicts > 0) {
    parts.push(`!${view.conflicts}`);
  }
  if (view.shelves > 0) {
    parts.push(`shelf:${view.shelves}`);
  }
  if (view.ahead > 0) {
    parts.push(`${aheadGlyph}${view.ahead}`);
  }
  if (view.behind > 0) {
    parts.push(`${behindGlyph}${view.behind}`);
  }

  return parts.join(" ");
}

function applyPromptView(view: PromptView, previousState: PromptExtensionRecord = createPromptExtensionRecord()): PromptExtensionRecord {
  const state = { ...previousState };
  state.text = "";
  state.hasLocalChanges = "";
  state.colorStatus = "";
  state.syncStatus = "";

  state.text = formatPromptText(view);

  const hasLocalChanges = view.added > 0 || view.changed > 0 || view.deleted > 0;
  let syncStatus = "";
  if (view.ahead > 0 && view.behind > 0) {
    syncStatus = "diverged";
  } else if (view.ahead > 0) {
    syncStatus = "ahead";
  } else if (view.behind > 0) {
    syncStatus = "behind";
  }

  state.syncStatus = syncStatus;
  if (view.conflicts > 0) {
    state.colorStatus = "conflicts";
  } else if (hasLocalChanges) {
    state.hasLocalChanges = "1";
    state.colorStatus = "changes";
  } else if (syncStatus) {
    state.colorStatus = syncStatus;
  }

  return state;
}

describe("oh-my-posh status extension", () => {
  it("keeps local-change color state while showing sync arrows", () => {
    const rec = applyPromptView({
      stream: "default",
      branch: "main",
      added: 2,
      changed: 1,
      deleted: 0,
      changelists: 1,
      defaultOpened: 3,
      conflicts: 0,
      shelves: 0,
      ahead: 6,
      behind: 4,
    });

    assert.equal(rec.text, "⎇ main +2 ~1 ↑6 ↓4");
    assert.equal(rec.hasLocalChanges, "1");
    assert.equal(rec.colorStatus, "changes");
    assert.equal(rec.syncStatus, "diverged");
  });

  it("keeps sync color state for clean branches with upstream work", () => {
    const rec = applyPromptView({
      stream: "default",
      branch: "main",
      added: 0,
      changed: 0,
      deleted: 0,
      changelists: 0,
      defaultOpened: 0,
      conflicts: 0,
      shelves: 0,
      ahead: 3,
      behind: 0,
    });

    assert.equal(rec.text, "⎇ main ↑3");
    assert.equal(rec.colorStatus, "ahead");
    assert.equal(rec.syncStatus, "ahead");
  });

  it("resets status-derived env vars on every view update", () => {
    const dirty = applyPromptView({
      stream: "default",
      branch: "main",
      added: 1,
      changed: 0,
      deleted: 0,
      changelists: 1,
      defaultOpened: 1,
      conflicts: 0,
      shelves: 0,
      ahead: 2,
      behind: 0,
    }, {
      text: "stale",
      hasLocalChanges: "stale",
      colorStatus: "stale",
      syncStatus: "stale",
    });
    const clean = applyPromptView({
      stream: "default",
      branch: "main",
      added: 0,
      changed: 0,
      deleted: 0,
      changelists: 0,
      defaultOpened: 0,
      conflicts: 0,
      shelves: 0,
      ahead: 0,
      behind: 0,
    }, dirty);

    assert.equal(dirty.colorStatus, "changes");
    assert.equal(dirty.syncStatus, "ahead");
    assert.equal(clean.text, "⎇ main");
    assert.equal(clean.hasLocalChanges, "");
    assert.equal(clean.colorStatus, "");
    assert.equal(clean.syncStatus, "");
  });
});
