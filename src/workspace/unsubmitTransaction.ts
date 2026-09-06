import { fs } from "../platform/hostFs.js";
import type { OpenAction } from "../domain/types.js";
import { readJsonStrict, writeJsonAtomic } from "./pending.js";
import { unsubmitTransactionPath, worktreesRoot } from "./paths.js";

const UNSUBMIT_TRANSACTION_VERSION = 1 as const;

export type UnsubmitPhase =
  | "prepared"
  | "ref-moved"
  | "index-restored"
  | "pending-recorded"
  | "state-updated"
  | "complete";

export interface UnsubmitExpectedPath {
  path: string;
  action: Extract<OpenAction, "add" | "edit" | "delete">;
  oldBlob: string | null;
  parentBlob: string | null;
  type: string;
}

export interface UnsubmitTransaction {
  version: 1;
  operationId: string;
  targetRef: string;
  stream: string | null;
  oldTip: string;
  parent: string;
  expected: UnsubmitExpectedPath[];
  changelist: string;
  recoveryRef: string;
  phase: UnsubmitPhase;
  createdAt: string;
  updatedAt: string;
}

export function readUnsubmitTransaction(workspaceDir: string, wtName: string): UnsubmitTransaction | null {
  const filePath = unsubmitTransactionPath(workspaceDir, wtName);
  if (!fs.existsSync(filePath)) {
    return null;
  }
  const transaction = readJsonStrict<UnsubmitTransaction | null>(filePath, null);
  if (transaction === null) {
    return null;
  }
  if (transaction.version !== UNSUBMIT_TRANSACTION_VERSION) {
    throw new Error(
      `workspace unsubmit-transaction.json is version ${transaction.version}, but this soda speaks version ${UNSUBMIT_TRANSACTION_VERSION}. ` +
        "Upgrade soda; it will not silently discard an incomplete unsubmit operation.",
    );
  }
  return transaction;
}

export function writeUnsubmitTransaction(
  workspaceDir: string,
  wtName: string,
  transaction: UnsubmitTransaction,
): void {
  transaction.updatedAt = new Date().toISOString();
  writeJsonAtomic(unsubmitTransactionPath(workspaceDir, wtName), transaction);
}

export function unsubmitPhaseAtLeast(transaction: UnsubmitTransaction, phase: UnsubmitPhase): boolean {
  const order: UnsubmitPhase[] = [
    "prepared",
    "ref-moved",
    "index-restored",
    "pending-recorded",
    "state-updated",
    "complete",
  ];
  return order.indexOf(transaction.phase) >= order.indexOf(phase);
}

export function findIncompleteUnsubmitTransactions(
  workspaceDir: string,
): Array<{ worktree: string; transaction: UnsubmitTransaction }> {
  const root = worktreesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }
  const found: Array<{ worktree: string; transaction: UnsubmitTransaction }> = [];
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    if (!entry.isDirectory()) {
      continue;
    }
    const transaction = readUnsubmitTransaction(workspaceDir, entry.name);
    if (transaction && transaction.phase !== "complete") {
      found.push({ worktree: entry.name, transaction });
    }
  }
  return found;
}
