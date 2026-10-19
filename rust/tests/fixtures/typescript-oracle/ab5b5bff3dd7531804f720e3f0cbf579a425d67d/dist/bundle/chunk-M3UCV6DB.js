import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  assertCurrentPersistentStoreById,
  readJsonStrict,
  writeJsonAtomic
} from "./chunk-EV4QPXXP.js";
import {
  conflictsPath
} from "./chunk-5OFI3CXK.js";

// src/workspace/conflicts.ts
var CONFLICTS_VERSION = 3;
var EMPTY = { version: CONFLICTS_VERSION, conflicts: [] };
function readConflicts(workspaceDir, wtName) {
  assertCurrentPersistentStoreById("worktree-conflicts", { workspaceDir, wtName });
  const state = readJsonStrict(conflictsPath(workspaceDir, wtName), structuredClone(EMPTY));
  if (state.version !== CONFLICTS_VERSION) {
    throw new Error(
      `workspace conflicts.json is version ${state.version}, but this soda speaks version ${CONFLICTS_VERSION}. Upgrade soda; it will not silently misread a newer conflict store.`
    );
  }
  return state;
}
function writeConflictsDirect(workspaceDir, wtName, state) {
  writeJsonAtomic(conflictsPath(workspaceDir, wtName), { version: CONFLICTS_VERSION, conflicts: state.conflicts });
}

export {
  readConflicts,
  writeConflictsDirect
};
