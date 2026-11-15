import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  readJsonStrict,
  writeJsonAtomic
} from "./chunk-EV4QPXXP.js";
import {
  mergeTransactionPath
} from "./chunk-5OFI3CXK.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/workspace/mergeTransaction.ts
var MERGE_TRANSACTION_VERSION = 2;
function readMergeTransaction(workspaceDir, wtName) {
  const p = mergeTransactionPath(workspaceDir, wtName);
  if (!fs.existsSync(p)) {
    return null;
  }
  const txn = readJsonStrict(p, null);
  if (txn === null) {
    return null;
  }
  if (txn.version !== MERGE_TRANSACTION_VERSION) {
    throw new Error(
      `workspace merge-transaction.json is version ${txn.version}, but this soda speaks version ${MERGE_TRANSACTION_VERSION}. An in-flight merge from an incompatible soda cannot be finalized safely. Discard it by deleting .sd's merge-transaction.json and conflicts.json for this worktree, then re-run the merge.`
    );
  }
  return txn;
}
function writeMergeTransactionDirect(workspaceDir, wtName, txn) {
  writeJsonAtomic(mergeTransactionPath(workspaceDir, wtName), txn);
}
function deleteMergeTransaction(workspaceDir, wtName) {
  const p = mergeTransactionPath(workspaceDir, wtName);
  if (fs.existsSync(p)) {
    fs.rmSync(p, { force: true });
  }
}
function mergeTransactionExists(workspaceDir, wtName) {
  return fs.existsSync(mergeTransactionPath(workspaceDir, wtName));
}

// src/workspace/testBarrier.ts
import path from "node:path";
var POLL_INTERVAL_MS = 50;
var MAX_WAIT_MS = 3e4;
function barrierPath(workspaceDir, name) {
  return path.join(workspaceDir, `.${name}`);
}
function barrierReachedPath(workspaceDir, name) {
  return path.join(workspaceDir, `.${name}.reached`);
}
async function awaitBarrier(workspaceDir, name) {
  const sentinel = barrierPath(workspaceDir, name);
  if (!fs.existsSync(sentinel)) {
    return;
  }
  const reached = barrierReachedPath(workspaceDir, name);
  fs.writeFileSync(reached, "");
  const deadline = Date.now() + MAX_WAIT_MS;
  try {
    while (fs.existsSync(sentinel) && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, POLL_INTERVAL_MS));
    }
    if (fs.existsSync(sentinel)) {
      throw new Error(
        `test barrier sentinel ${sentinel} was not cleared within ${MAX_WAIT_MS}ms. This file is a test-only hook; remove it.`
      );
    }
  } finally {
    fs.rmSync(reached, { force: true });
  }
}

export {
  readMergeTransaction,
  writeMergeTransactionDirect,
  deleteMergeTransaction,
  mergeTransactionExists,
  awaitBarrier
};
