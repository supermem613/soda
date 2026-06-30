export type UndoRedoCoverageCategory = "cycle-covered" | "read-preserves-redo" | "explicit-exception" | "exempt";

export interface UndoRedoCoverageTestRef {
  file: string;
  name: string;
}

export interface UndoRedoCoverageSpec {
  command: string;
  reason?: string;
  test?: UndoRedoCoverageTestRef;
}

export interface UndoRedoCoverageGroup {
  commands: UndoRedoCoverageSpec[];
}

export const UNDO_REDO_COVERAGE: Record<UndoRedoCoverageCategory, UndoRedoCoverageGroup> = {
  "cycle-covered": {
    commands: [
      { command: "submit", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "undoes and redoes a submitted changelist by restoring HEAD and pending state" } },
      { command: "reopen", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "undoes and redoes changelist metadata operations" } },
      { command: "stream", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "undoes and redoes stream switches" } },
      { command: "shelve", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "undoes and redoes shelve operations" } },
      { command: "undo", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "undoes and redoes a submitted changelist by restoring HEAD and pending state" } },
      { command: "redo", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "undoes and redoes a submitted changelist by restoring HEAD and pending state" } },
    ],
  },
  "read-preserves-redo": {
    commands: [
      { command: "doctor", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "read-only commands preserve redo history" } },
      { command: "schema", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "read-only commands preserve redo history" } },
      { command: "opened", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "read-only commands preserve redo history" } },
      { command: "status", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "read-only commands preserve redo history" } },
      { command: "files", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "read-only commands preserve redo history" } },
      { command: "print", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "read-only commands preserve redo history" } },
      { command: "changes", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "read-only commands preserve redo history" } },
      { command: "log", test: { file: "test/e2e/scenarios/undo-redo.test.ts", name: "read-only commands preserve redo history" } },
    ],
  },
  "explicit-exception": {
    commands: [
      { command: "update", reason: "Self-update is a maintenance command outside the current undo/redo stack." },
      { command: "revert", reason: "Revert mutates workspace state in a way that is not part of the initial undo/redo coverage set." },
      { command: "chunk", reason: "Chunk ownership edits are local bookkeeping and are not yet modeled by undo/redo." },
      { command: "resolve", reason: "Conflict resolution is a specialized workflow that is not yet covered by redo cycles." },
      { command: "continue", reason: "Conflict continuation is a transaction-state command outside the initial coverage set." },
      { command: "abort", reason: "Conflict abort restores a pre-transaction state outside the initial coverage set." },
      { command: "merge", reason: "Merge operations involve stream-level state and are not yet covered by undo/redo." },
      { command: "vdiff", reason: "Visual diff is a read-only viewer and is not part of the current undo/redo cycle model." },
      { command: "pull", reason: "Inbound reconciliation is a networked workflow outside the current undo/redo coverage." },
      { command: "push", reason: "Publish operations are networked workflows outside the current undo/redo coverage." },
      { command: "config", reason: "Configuration edits are not part of the current undo/redo state model." },
      { command: "init", reason: "Repository initialization is a bootstrap operation outside the current undo/redo coverage." },
      { command: "connect", reason: "Repository connection is a bootstrap operation outside the current undo/redo coverage." },
      { command: "clone", reason: "Repository cloning is a bootstrap operation outside the current undo/redo coverage." },
      { command: "sync", reason: "Sync is a networked reconciliation workflow outside the current undo/redo coverage." },
      { command: "restore", reason: "Restore rewrites file content in a way that is not yet covered by redo cycles." },
      { command: "change", reason: "Change creates or deletes pending CL metadata outside the initial undo/redo set." },
      { command: "label", reason: "Label mutations are not part of the current undo/redo coverage model." },
      { command: "pack", reason: "Packing changelists creates artifacts outside the current undo/redo state model." },
      { command: "apply", reason: "Applying a pack mutates workspace state in a workflow not yet covered by redo cycles." },
      { command: "recovery", reason: "Recovery state imports and exports are operational tooling outside the current undo/redo model." },
      { command: "unshelve", reason: "Unshelve restores shelved work in a workflow not yet covered by redo cycles." },
      { command: "sidequest", reason: "Sidequest worktree orchestration is a separate lifecycle workflow outside the initial coverage set." },
      { command: "chunks", reason: "The current read-only redo-history scenario does not exercise 'chunks' yet; keep this as an explicit temporary gap until coverage is added." },
      { command: "conflicts", reason: "The current read-only redo-history scenario does not exercise 'conflicts' yet; keep this as an explicit temporary gap until coverage is added." },
      { command: "diff", reason: "The current read-only redo-history scenario does not exercise 'diff' yet; keep this as an explicit temporary gap until coverage is added." },
      { command: "blackbox", reason: "The current read-only redo-history scenario does not exercise 'blackbox' yet; keep this as an explicit temporary gap until coverage is added." },
      { command: "materialize", reason: "The current read-only redo-history scenario does not exercise 'materialize' yet; keep this as an explicit temporary gap until coverage is added." },
      { command: "describe", reason: "The current read-only redo-history scenario does not exercise 'describe' yet; keep this as an explicit temporary gap until coverage is added." },
      { command: "filelog", reason: "The current read-only redo-history scenario does not exercise 'filelog' yet; keep this as an explicit temporary gap until coverage is added." },
      { command: "labels", reason: "The current read-only redo-history scenario does not exercise 'labels' yet; keep this as an explicit temporary gap until coverage is added." },
    ],
  },
  exempt: {
    commands: [
      { command: "help" },
    ],
  },
};
