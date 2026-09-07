import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { unsubmitTransactionPath } from "../../src/workspace/paths.js";
import {
  readUnsubmitTransaction,
  unsubmitBase,
  unsubmitChangelist,
  unsubmitMode,
  unsubmitRemovedCommitCount,
  type UnsubmitTransactionV1,
  type UnsubmitTransactionV2,
} from "../../src/workspace/unsubmitTransaction.js";

type TransactionFixture = {
  version: number;
};

function withTransactionFile<T>(
  transaction: TransactionFixture,
  test: (workspaceDir: string, wtName: string) => T,
): T {
  const workspaceDir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-unsubmit-transaction-"));
  const wtName = "default";
  const filePath = unsubmitTransactionPath(workspaceDir, wtName);
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, JSON.stringify(transaction, null, 2) + "\n", "utf8");
  try {
    return test(workspaceDir, wtName);
  } finally {
    fs.rmSync(workspaceDir, { recursive: true, force: true });
  }
}

const v1: UnsubmitTransactionV1 = {
  version: 1,
  operationId: "v1-operation",
  targetRef: "refs/heads/main",
  stream: null,
  oldTip: "old-tip",
  parent: "v1-parent",
  expected: [],
  changelist: "1234.1",
  recoveryRef: "refs/sd/recovery/unsubmit/v1-operation",
  phase: "prepared",
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
};

const v2: UnsubmitTransactionV2 = {
  version: 2,
  operationId: "v2-operation",
  mode: "range",
  base: "v2-base",
  removedCommits: 3,
  expected: [],
  changelist: null,
  recoveryRef: "refs/sd/recovery/unsubmit/v2-operation",
  targetRef: "refs/heads/main",
  stream: null,
  oldTip: "old-tip",
  phase: "prepared",
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
};

describe("workspace/unsubmitTransaction", () => {
  it("reads and normalizes a v1 transaction without rewriting it", () => {
    withTransactionFile(v1, (workspaceDir, wtName) => {
      const filePath = unsubmitTransactionPath(workspaceDir, wtName);
      const before = fs.readFileSync(filePath, "utf8");
      const transaction = readUnsubmitTransaction(workspaceDir, wtName);
      assert.deepEqual(transaction, v1);
      assert.equal(unsubmitBase(transaction!), v1.parent);
      assert.equal(unsubmitMode(transaction!), "single");
      assert.equal(unsubmitRemovedCommitCount(transaction!), 1);
      assert.equal(unsubmitChangelist(transaction!), v1.changelist);
      assert.equal(fs.readFileSync(filePath, "utf8"), before);
    });
  });

  it("reads and normalizes a v2 range transaction with a nullable changelist", () => {
    withTransactionFile(v2, (workspaceDir, wtName) => {
      const transaction = readUnsubmitTransaction(workspaceDir, wtName);
      assert.deepEqual(transaction, v2);
      assert.equal(unsubmitBase(transaction!), v2.base);
      assert.equal(unsubmitMode(transaction!), v2.mode);
      assert.equal(unsubmitRemovedCommitCount(transaction!), v2.removedCommits);
      assert.equal(unsubmitChangelist(transaction!), null);
    });
  });

  it("fails loudly for an unknown transaction version", () => {
    withTransactionFile(
      { ...v1, version: 9 },
      (workspaceDir, wtName) => {
        assert.throws(
          () => readUnsubmitTransaction(workspaceDir, wtName),
          /is version 9, but this soda speaks versions 1 and 2/,
        );
      },
    );
  });
});
