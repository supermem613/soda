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
 // Absent on older payloads. soda captures it the first time a worktree leaves
 // the default stream, so the formatter falls back to "main".
 defaultBranch?: string;
 // False for a plain git repo with no soda stream registry.
 initialized?: boolean;
 added: number;
 changed: number;
 deleted: number;
 changelists: number;
 defaultOpened: number;
 conflicts: number;
 shelves: number;
 ahead: number;
 behind: number;
 // Present only on a terminal orphaned sidequest husk. That summary omits the
 // live stream, branch, and count fields, so these identify the dead stream.
 terminal?: boolean;
 sidequestState?: string;
 sidequestStream?: string;
 sidequestName?: string;
}

function createPromptExtensionRecord(): PromptExtensionRecord {
  return {
    text: "",
    hasLocalChanges: "",
    colorStatus: "",
    syncStatus: "",
  };
}

function promptIdentity(view: PromptView): string {
  const stream = view.stream ?? "";
  const branch = view.branch ?? "";

  // A plain git repo has no stream registry. soda still reports the `default`
  // stream there, so keying off the stream name alone would render every plain
  // repo as the literal word "default". The branch is the whole identity.
  if (view.initialized === false) {
    return branch && branch !== "HEAD" ? branch : stream;
  }

  if (!stream) {
    return branch;
  }
  if (!branch) {
    return stream;
  }

  // Show the branch only when it is not the one the stream is expected to sit
  // on. A stream parked on its own branch or on the repo default adds no
  // information, but a stream pointing somewhere else is state the user must
  // see.
  const defaultBranch = view.defaultBranch ? view.defaultBranch : "main";
  if (branch === stream || branch === defaultBranch) {
    return stream;
  }

  // The branch glyph, not an arrow. statusline.ps1 already spends "->" on the
  // remote branch a stream publishes to, so reusing it here would read as a
  // push target rather than the local branch HEAD sits on.
  const gitBranchGlyph = String.fromCodePoint(0x2387);
  return `${stream} ${gitBranchGlyph} ${branch}`;
}

function formatPromptText(view: PromptView): string {
  // A terminal orphaned sidequest husk exposes its identity through the
  // sidequest stream. Its live stream, branch, and count fields are absent, so
  // return the dead stream name before the count formatting below runs.
  if (view.terminal === true || view.sidequestState === "orphaned") {
    return view.sidequestStream ?? view.sidequestName ?? "";
  }

  const aheadGlyph = String.fromCodePoint(0x2191);
  const behindGlyph = String.fromCodePoint(0x2193);
  const name = promptIdentity(view);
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

  // A terminal orphaned sidequest husk is a distinct dormant state that owns the
  // color ahead of the live conflict, change, and sync signals. Those are all
  // absent on the husk anyway, so branch before evaluating them.
  if (view.terminal === true || view.sidequestState === "orphaned") {
    state.colorStatus = "orphaned";
    return state;
  }

  const hasLocalChanges = view.added > 0 || view.changed > 0 || view.deleted > 0;
  let syncStatus = "";
  if (view.ahead > 0 && view.behind > 0) {
    syncStatus = "diverged";
  } else if (view.ahead > 0) {
    syncStatus = "ahead";
  } else if (view.behind > 0) {
    syncStatus = "behind";
  }

  if (view.conflicts > 0) {
    state.colorStatus = "conflicts";
  } else if (hasLocalChanges) {
    state.hasLocalChanges = "1";
    state.colorStatus = "changes";
  } else if (syncStatus) {
    state.syncStatus = syncStatus;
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

    assert.equal(rec.text, "default +2 ~1 ↑6 ↓4");
    assert.equal(rec.hasLocalChanges, "1");
    assert.equal(rec.colorStatus, "changes");
    assert.equal(rec.syncStatus, "");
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

    assert.equal(rec.text, "default ↑3");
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
    assert.equal(dirty.syncStatus, "");
    assert.equal(clean.text, "default");
    assert.equal(clean.hasLocalChanges, "");
    assert.equal(clean.colorStatus, "");
    assert.equal(clean.syncStatus, "");
  });

  it("renders a terminal orphaned sidequest husk as the stream name in the orphaned color", () => {
    const rec = applyPromptView({
      branch: "",
      added: 0,
      changed: 0,
      deleted: 0,
      changelists: 0,
      defaultOpened: 0,
      conflicts: 0,
      shelves: 0,
      ahead: 0,
      behind: 0,
      terminal: true,
      sidequestState: "orphaned",
      sidequestStream: "sd-relay-sd-status-ghosts",
      sidequestName: "sd-relay-sd-status-ghosts",
    });

    assert.equal(rec.text, "sd-relay-sd-status-ghosts");
    assert.equal(rec.colorStatus, "orphaned");
    assert.equal(rec.hasLocalChanges, "");
    assert.equal(rec.syncStatus, "");
  });
});

describe("oh-my-posh identity slot", () => {
  const gitBranchGlyph = String.fromCodePoint(0x2387);
  const clean = {
    added: 0,
    changed: 0,
    deleted: 0,
    changelists: 0,
    defaultOpened: 0,
    conflicts: 0,
    shelves: 0,
    ahead: 0,
    behind: 0,
  };

  it("shows the stream alone when it sits on the repo default branch", () => {
    const rec = applyPromptView({ ...clean, stream: "default", branch: "main", defaultBranch: "main" });

    assert.equal(rec.text, "default");
  });

  it("shows the branch when the default stream sits on a feature branch", () => {
    const rec = applyPromptView({
      ...clean,
      stream: "default",
      branch: "user/marcusm/prompt-branch",
      defaultBranch: "main",
    });

    assert.equal(rec.text, `default ${gitBranchGlyph} user/marcusm/prompt-branch`);
  });

  it("falls back to main as the default branch when soda has not captured one", () => {
    const onDefault = applyPromptView({ ...clean, stream: "default", branch: "main" });
    const onFeature = applyPromptView({ ...clean, stream: "default", branch: "user/marcusm/prompt-branch" });

    assert.equal(onDefault.text, "default");
    assert.equal(onFeature.text, `default ${gitBranchGlyph} user/marcusm/prompt-branch`);
  });

  it("shows a named stream alone when it sits on its own branch", () => {
    const rec = applyPromptView({ ...clean, stream: "feature-x", branch: "feature-x", defaultBranch: "main" });

    assert.equal(rec.text, "feature-x");
  });

  it("shows the branch when a named stream sits somewhere unexpected", () => {
    const rec = applyPromptView({
      ...clean,
      stream: "feature-x",
      branch: "user/marcusm/prompt-branch",
      defaultBranch: "main",
    });

    assert.equal(rec.text, `feature-x ${gitBranchGlyph} user/marcusm/prompt-branch`);
  });

  it("renders a plain git repo as its branch rather than the default stream name", () => {
    const rec = applyPromptView({
      ...clean,
      stream: "default",
      branch: "user/marcusm/prompt-branch",
      initialized: false,
    });

    assert.equal(rec.text, "user/marcusm/prompt-branch");
  });

  it("keeps the identity ahead of the count suffixes", () => {
    const rec = applyPromptView({
      ...clean,
      stream: "default",
      branch: "user/marcusm/prompt-branch",
      defaultBranch: "main",
      added: 2,
      behind: 1,
    });

    assert.equal(rec.text, `default ${gitBranchGlyph} user/marcusm/prompt-branch +2 ${String.fromCodePoint(0x2193)}1`);
  });
});
