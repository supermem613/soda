export type UndoRedoCoverageCategory = "cycle-covered" | "read-preserves-redo" | "explicit-exception" | "exempt";

import type { ExemptionWorkflow } from "../../src/journal/undoRedoExemptionWorkflows.js";

export interface UndoRedoCoverageTestRef {
  file: string;
  name: string;
}

export interface UndoRedoCoverageSpec {
  command: string;
  reason?: string;
  workflow?: ExemptionWorkflow;
  test?: UndoRedoCoverageTestRef;
}

export interface UndoRedoCoverageGroup {
  commands: UndoRedoCoverageSpec[];
}

export function undoRedoCoverageSpecs(): UndoRedoCoverageSpec[] {
  return Object.values(UNDO_REDO_COVERAGE).flatMap((group) => [...group.commands]);
}

export const UNDO_REDO_COVERAGE = {
  "cycle-covered": {
    commands: [
      { command: "add", test: { file: "test/component/add.test.ts", name: "undoes and redoes a forced addition while preserving the file bytes" } },
      { command: "submit", test: { file: "test/component/undo-redo.test.ts", name: "undoes and redoes a submitted changelist by restoring HEAD and pending state" } },
      { command: "assign", test: { file: "test/component/undo-redo.test.ts", name: "undoes and redoes changelist metadata operations" } },
      { command: "stream", test: { file: "test/component/undo-redo.test.ts", name: "undoes and redoes stream switches" } },
      { command: "shelf", test: { file: "test/component/undo-redo.test.ts", name: "undoes and redoes shelf operations" } },
      { command: "undo", test: { file: "test/component/undo-redo.test.ts", name: "undoes and redoes a submitted changelist by restoring HEAD and pending state" } },
      { command: "redo", test: { file: "test/component/undo-redo.test.ts", name: "undoes and redoes a submitted changelist by restoring HEAD and pending state" } },
      { command: "revert", test: { file: "test/component/undo-redo-revert.test.ts", name: "undoes and redoes a revert by restoring pending changelist and worktree state" } },
      { command: "reword", test: { file: "test/component/undo-redo-reword.test.ts", name: "undoes and redoes a reword by restoring the changelist description" } },
      { command: "change", test: { file: "test/component/undo-redo-local-commands.test.ts", name: "undoes and redoes change creation" } },
      { command: "chunk", test: { file: "test/component/undo-redo-chunk.test.ts", name: "undoes and redoes a chunk ownership move by restoring pending changelist state" } },
      { command: "rewind", test: { file: "test/component/undo-redo-rewind.test.ts", name: "undoes and redoes a rewind by restoring and re-applying working-tree bytes" } },
    ],
  },
  "read-preserves-redo": {
    commands: [
      { command: "doctor", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "schema", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "opened", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "status", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "files", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "print", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "history", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "journal", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "chunks", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "conflicts", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "diff", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "tdiff", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "review", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "vdiff", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "materialize", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "describe", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "annotate", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "filelog", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
      { command: "labels", test: { file: "test/component/undo-redo-read-commands.test.ts", name: "read-only commands preserve redo history" } },
    ],
  },
  "explicit-exception": {
    commands: [
      { command: "update", workflow: "client-update", reason: "Self-update is a maintenance workflow that rebuilds the client and is not part of the current undo/redo cycle." },
      { command: "resolve", workflow: "merge-conflict", reason: "Merge-conflict resolution mutates carried conflict state and is not part of the current undo/redo cycle." },
      { command: "continue", workflow: "merge-conflict", reason: "Merge-conflict continuation advances a conflict transaction and is not part of the current undo/redo cycle." },
      { command: "abort", workflow: "merge-conflict", reason: "Merge-conflict abort restores pre-transaction state and is not part of the current undo/redo cycle." },
      { command: "merge", workflow: "merge-conflict", reason: "Merge operations reconcile stream-level state and are not part of the current undo/redo cycle." },
      { command: "pull", workflow: "network", reason: "Pull performs network reconciliation and is not part of the current undo/redo cycle." },
      { command: "push", workflow: "network", reason: "Push performs a network publish step and is not part of the current undo/redo cycle." },
      { command: "config", workflow: "configuration", reason: "Config edits mutate local configuration state and are not part of the current undo/redo cycle." },
      { command: "init", workflow: "bootstrap", reason: "Repository initialization is a bootstrap workflow that creates repo state and is not part of the current undo/redo cycle." },
      { command: "connect", workflow: "bootstrap", reason: "Repository connection is a bootstrap workflow that attaches a repo and is not part of the current undo/redo cycle." },
      { command: "clone", workflow: "bootstrap", reason: "Repository cloning is a bootstrap workflow that creates a new workspace and is not part of the current undo/redo cycle." },
      { command: "sync", workflow: "network", reason: "Sync performs network reconciliation and publish steps and is not part of the current undo/redo cycle." },
      { command: "clean", workflow: "recovery", reason: "Clean removes untracked working-tree files under its own recovery .dpk snapshot and is not part of the current undo/redo cycle." },
      { command: "unsubmit", workflow: "recovery", reason: "Unsubmit rewrites the current local tip under its own durable transaction and recovery ref, so it is recovered by retrying the command rather than by the undo stack." },
      { command: "label", workflow: "reference-tag", reason: "Label mutations create or delete tags and are not part of the current undo/redo cycle." },
      { command: "pack", workflow: "artifact", reason: "Pack bundles a changelist into a portable .dpk artifact and is not part of the current undo/redo cycle." },
      { command: "apply", workflow: "artifact", reason: "Apply imports a portable .dpk artifact into the workspace and is not part of the current undo/redo cycle." },
      { command: "recovery", workflow: "recovery", reason: "Recovery import/export manages recovery artifacts and is not part of the current undo/redo cycle." },
      { command: "repair", workflow: "merge-conflict", reason: "Repair opens a durable merge-conflict transaction and is not part of the current undo/redo cycle." },
      { command: "report", workflow: "artifact", reason: "Report packages local diagnostic artifacts and is not part of the current undo/redo cycle." },
      { command: "sidequest", workflow: "sidequest", reason: "Sidequest worktree orchestration is a separate lifecycle workflow and is not part of the current undo/redo cycle." },
      { command: "uninit", workflow: "bootstrap", reason: "Uninit tears down the repo workspace and git interlock state and is not part of the current undo/redo cycle." },
      { command: "hooks", workflow: "configuration", reason: "Hooks integrate and status inspect or mutate local git hook configuration outside the current undo/redo cycle." },
      { command: "dev", workflow: "configuration", reason: "Developer git interlock commands toggle maintenance state on git hooks and are not part of the current undo/redo cycle." },
    ],
  },
  exempt: {
    commands: [
      { command: "help" },
    ],
  },
} as const;
