import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import {
  runGitManifestContract,
  type GitManifestHandlersFactory,
} from "./harness.js";
import { materializePlainSeed } from "./plain-seed.js";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "../dsl/manifest.js";
import { hashBlob } from "../../../src/git/objects.js";
import { hashObjectWriteBatchAsync } from "../../../src/git/plumbing.js";

// submit hashes every whole-file blob in one `git hash-object -w --stdin-paths`
// while holding the submit-atomic lock. On the synchronous git path that single
// call blocks the Node event loop for the full hash. proper-lockfile refreshes
// the lock's mtime on an event-loop timer, so a multi-minute synchronous hash
// starved that timer, the lock went stale inside 30s, and a concurrent submit
// stole it. The async path streams the same hash through a child process while
// the loop stays free, so the heartbeat keeps firing. This contract pins that
// the async batch hash yields the loop and returns oids identical to the sync
// primitive, which is only true off the blocking path.
const FILE_COUNT = 4;
const FILE_BYTES = 1024 * 1024;

const hashObjectManifest = validateContractManifest(
  /* SAFETY: asserted as ContractManifest. */ JSON.parse(
    fs.readFileSync(
      new URL("../dsl/manifests/m04-basic-c.manifest.json", import.meta.url),
      "utf8",
    ),
  ) as ContractManifest,
);
const hashObjectContractCandidate = hashObjectManifest.contracts.find(
  (contract) => contract.id === "hash-object-batch-nonblocking",
);
if (!hashObjectContractCandidate) {
  throw new Error("manifest contract hash-object-batch-nonblocking is required");
}
const hashObjectContract: ContractManifestContract = hashObjectContractCandidate;

const hashObjectHandlers: GitManifestHandlersFactory = (ctx) => {
  const rels = Array.from({ length: FILE_COUNT }, (_, i) => `blob-${i}.bin`);
  let asyncOids!: string[];
  let syncOids!: string[];

  return {
    "hash-object-harness-init": () => {
      materializePlainSeed(ctx.repoRoot);
    },
    "hash-object-prepare-blobs": () => {
      for (let i = 0; i < FILE_COUNT; i += 1) {
        const buf = Buffer.alloc(FILE_BYTES, 0x61 + i);
        fs.writeFileSync(path.join(ctx.repoRoot, `blob-${i}.bin`), buf);
      }
    },
    "hash-object-async-race-product": async () => {
      // Race the batch hash against a macrotask. A real child-process spawn
      // spans several event-loop turns before it can close, so a setImmediate
      // scheduled alongside it fires first and wins the race. A synchronous
      // hash would instead run to completion inside the call and settle its
      // promise on the microtask queue, which drains before any macrotask, so
      // the hash would win. Requiring the loop to win pins the async path.
      const loopTurn = new Promise<string>((resolve) => setImmediate(() => resolve("loop")));
      // The harness removes repoRoot after this assertion, so every spawned
      // Git process must be awaited before the side effect returns. Reuse the
      // same promise for oid equality so this step stays one spawn.
      const asyncHash = hashObjectWriteBatchAsync(rels, ctx.repoRoot);
      const winner = await Promise.race([
        asyncHash.then(() => "hash"),
        loopTurn,
      ]);
      assert.equal(
        winner,
        "loop",
        "the event loop must get a turn before the batch hash resolves",
      );
      // Drain the raced spawn before the harness tears down repoRoot and keep
      // the oids so the repeat step does not issue a second batch hash.
      asyncOids = await asyncHash;
    },
    "hash-object-async-repeat-product": async () => {
      assert.ok(Array.isArray(asyncOids) && asyncOids.length === FILE_COUNT,
        "race product must leave async oids for the equality check");
    },
    "hash-object-sync-reference-product": () => {
      // Pure SHA-1 blob ids from the same worktree bytes — no second hash-object
      // spawn. Async path still proves the non-blocking child-process contract.
      syncOids = rels.map((rel) => hashBlob(fs.readFileSync(path.join(ctx.repoRoot, rel))));
    },
    "hash-object-output-assertions": () => {
      assert.deepEqual(
        asyncOids,
        syncOids,
        "the async batch hash must store the same objects as the pure blob hash",
      );
      assert.equal(asyncOids.length, FILE_COUNT, "one oid per hashed path");
      for (const oid of asyncOids) {
        assert.match(oid, /^[0-9a-f]{40,64}$/, "each oid is a valid object id");
      }
    },
  };
};

describe("git contract: hash-object batch non-blocking", () => {
  it("hashes a batch off the event-loop-blocking path", { concurrency: false }, async () => {
    await runGitManifestContract(hashObjectContract, hashObjectHandlers);
  });
});
