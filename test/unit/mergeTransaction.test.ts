import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  readMergeTransaction,
  writeMergeTransactionDirect,
  deleteMergeTransaction,
  mergeTransactionExists,
} from "../../src/workspace/mergeTransaction.js";
import { mergeTransactionPath } from "../../src/workspace/paths.js";
import type { MergeTransaction } from "../../src/domain/types.js";

function tmpWorkspace(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-txn-")));
}

function sample(): MergeTransaction {
  return {
    version: 2,
    id: "abc",
    origin: "branch-divergence",
    currentCommit: "1111111111111111111111111111111111111111",
    incomingCommit: "2222222222222222222222222222222222222222",
    base: "0000000000000000000000000000000000000000",
    partialTree: "3333333333333333333333333333333333333333",
    conflictPaths: ["src/a.ts"],
    targetRef: "refs/sd/streams/feature-x",
    remote: { name: "origin", branch: "shared", observedTip: "2222222222222222222222222222222222222222" },
    createdAt: "2026-01-01T00:00:00.000Z",
  };
}

function defaultBranchSample(origin: "pull" | "sync-step"): MergeTransaction {
  return {
    ...sample(),
    id: `${origin}-default-branch`,
    origin,
    targetRef: "refs/heads/main",
    remote: { name: "origin", branch: "main", observedTip: "2222222222222222222222222222222222222222" },
  };
}

describe("merge transaction sidecar (versioned)", () => {
  it("returns null when absent and reports existence", () => {
    const dir = tmpWorkspace();
    try {
      assert.equal(readMergeTransaction(dir, "wt"), null);
      assert.equal(mergeTransactionExists(dir, "wt"), false);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("round-trips a transaction including the durable partial tree and conflict paths", () => {
    const dir = tmpWorkspace();
    try {
      writeMergeTransactionDirect(dir, "wt", sample());
      assert.equal(mergeTransactionExists(dir, "wt"), true);
      const read = readMergeTransaction(dir, "wt");
      assert.ok(read);
      assert.equal(read!.partialTree, "3333333333333333333333333333333333333333");
      assert.deepEqual(read!.conflictPaths, ["src/a.ts"]);
      assert.equal(read!.remote?.observedTip, "2222222222222222222222222222222222222222");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("round-trips default-branch pull and sync-step finalizer metadata", () => {
    const dir = tmpWorkspace();
    try {
      writeMergeTransactionDirect(dir, "pull-wt", defaultBranchSample("pull"));
      writeMergeTransactionDirect(dir, "sync-wt", defaultBranchSample("sync-step"));

      const pull = readMergeTransaction(dir, "pull-wt");
      assert.equal(pull?.origin, "pull");
      assert.equal(pull?.targetRef, "refs/heads/main");
      assert.equal(pull?.remote?.branch, "main");

      const sync = readMergeTransaction(dir, "sync-wt");
      assert.equal(sync?.origin, "sync-step");
      assert.equal(sync?.targetRef, "refs/heads/main");
      assert.equal(sync?.remote?.observedTip, sync?.incomingCommit);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("deletes the transaction", () => {
    const dir = tmpWorkspace();
    try {
      writeMergeTransactionDirect(dir, "wt", sample());
      deleteMergeTransaction(dir, "wt");
      assert.equal(mergeTransactionExists(dir, "wt"), false);
      assert.equal(readMergeTransaction(dir, "wt"), null);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("retains a transaction with an invalid ownership finalization identity for inspection", () => {
    const dir = tmpWorkspace();
    try {
      const file = mergeTransactionPath(dir, "wt");
      fs.mkdirSync(path.dirname(file), { recursive: true });
      const raw = JSON.stringify({ ...sample(), ownershipFinalization: { operationId: 7, commit: "not-a-commit" } });
      fs.writeFileSync(file, raw);
      assert.throws(() => readMergeTransaction(dir, "wt"), /operationId|commit/);
      assert.equal(fs.readFileSync(file, "utf8"), raw);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("refuses an incompatible (older v1, no partial tree) transaction instead of mis-finalizing it", () => {
    const dir = tmpWorkspace();
    try {
      const p = mergeTransactionPath(dir, "wt");
      fs.mkdirSync(path.dirname(p), { recursive: true });
      // A v1 transaction lacks partialTree/conflictPaths and cannot finalize correctly.
      fs.writeFileSync(p, JSON.stringify({ version: 1, id: "old", origin: "branch-divergence" }));
      assert.throws(() => readMergeTransaction(dir, "wt"), /version 1/);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("refuses a newer-versioned transaction", () => {
    const dir = tmpWorkspace();
    try {
      const p = mergeTransactionPath(dir, "wt");
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(p, JSON.stringify({ version: 3 }));
      assert.throws(() => readMergeTransaction(dir, "wt"), /version 3/);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
