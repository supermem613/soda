// AUDIT KEEP_REAL_GIT: real merge blob reads beyond sync maxBuffer
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import {
  runGitManifestContract,
  type GitManifestHandlersFactory,
} from "./harness.js";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "../dsl/manifest.js";
import { setMaxGitBuffer } from "../../../src/platform/proc.js";
import { mergeCommits } from "../../../src/merge/mergeCommits.js";

// mergeCommits prefetches every blob the merge needs across base, ours, and
// theirs through one `git cat-file --batch`, so its stdout is the concatenation
// of all those blob contents. On the synchronous git path that stdout is
// captured by a spawnSync buffer, so a divergence whose changed blobs exceed
// the cap (886MiB across 1,866 blobs in the field) crashed `sd sync` with
// `spawnSync git ENOBUFS`. The streaming async git path has no such cap. This
// contract pins that a merge needing more blob content than the sync cap
// completes, which is only true off the capped path.
//
// The cap is lowered for the assertion rather than met with a 257MB blob. What
// the contract pins is the branch taken when content exceeds the CONFIGURED
// buffer, so a 2MiB blob against a 1MiB cap exercises exactly the same branch
// and still fails loudly if this ever regresses onto the sync path.
const SYNC_BUFFER_LIMIT_BYTES = 1024 * 1024;
const OVER_SYNC_BUFFER_BYTES = 2 * 1024 * 1024;
const LEAD_SENTINEL = 0x41;
const TAIL_SENTINEL = 0x5a;

const largeBlobManifest = validateContractManifest(
  JSON.parse(
    fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/dsl/manifests/m08-lifecycle-largeblob.manifest.json"),
      "utf8",
    ),
  ) as ContractManifest,
);
const largeBlobMergeContractCandidate = largeBlobManifest.contracts.find(
  (contract) => contract.id === "merge-commits-large-blob",
);
if (!largeBlobMergeContractCandidate) {
  throw new Error("manifest contract merge-commits-large-blob is required");
}
const largeBlobMergeContract: ContractManifestContract = largeBlobMergeContractCandidate;

const largeBlobMergeHandlers: GitManifestHandlersFactory = (ctx, commands) => {
  let base: string;
  let buf: Buffer;
  let ours: string;
  let result: Awaited<ReturnType<typeof mergeCommits>>;
  let merged: string[];

  return {
    "largeblob-harness-init": () => {
      const init = ctx.runCommand(["init"]);
      assert.equal(init.status, 0, "git init should succeed for contract cards");
    },
    "largeblob-config-user-name": () => {
      assert.equal(ctx.runCommand(["config", "--local", "user.name", "Contract Card"]).status, 0);
    },
    "largeblob-config-user-email": () => {
      assert.equal(ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]).status, 0);
    },
    "largeblob-seed-file": () => {
      ctx.writeFile("seed.txt", "seed\n");
    },
    "largeblob-git-add-seed": () => {
      const add = ctx.runCommand(["add", "seed.txt"]);
      commands.push(add);
      assert.equal(add.status, 0);
    },
    "largeblob-git-commit-seed": () => {
      const commit = ctx.runCommand(["commit", "-m", "seed"]);
      commands.push(commit);
      assert.equal(commit.status, 0);
    },
    "largeblob-base-head": () => {
      base = ctx.runCommand(["rev-parse", "HEAD"]).stdout.trim();
    },
    "largeblob-size-facet": () => {
      buf = Buffer.alloc(OVER_SYNC_BUFFER_BYTES, 0x61);
      buf[0] = LEAD_SENTINEL;
      buf[buf.length - 1] = TAIL_SENTINEL;
    },
    "largeblob-write-blob": () => {
      fs.writeFileSync(path.join(ctx.repoRoot, "big.bin"), buf);
    },
    "largeblob-git-add-blob": () => {
      assert.equal(ctx.runCommand(["add", "big.bin"]).status, 0);
    },
    "largeblob-git-commit-blob": () => {
      assert.equal(ctx.runCommand(["commit", "-m", "large blob"]).status, 0);
    },
    "largeblob-ours-head": () => {
      ours = ctx.runCommand(["rev-parse", "HEAD"]).stdout.trim();
    },
    "largeblob-configure-sync-buffer": () => {
      setMaxGitBuffer(SYNC_BUFFER_LIMIT_BYTES);
    },
    "largeblob-merge-product": async () => {
      const scratchIndex = path.join(ctx.repoRoot, ".merge-index");
      try {
        result = await mergeCommits(ctx.repoRoot, { base, ours, theirs: base }, scratchIndex);
      } finally {
        setMaxGitBuffer();
      }
    },
    "largeblob-no-conflicts": () => {
      assert.equal(result.conflicts.length, 0, "an ours-only add is not a conflict");
    },
    "largeblob-merged-tree": () => {
      merged = ctx.runCommand(["ls-tree", "-r", "--name-only", result.tree]).stdout.split("\n");
    },
    "largeblob-survives-merge": () => {
      assert.ok(merged.includes("big.bin"), "the large ours-only blob should survive into the merged tree");
    },
  };
};

describe("git contract: mergeCommits large blob", () => {
  it("merges a divergence whose blob reads exceed the sync git buffer", { concurrency: false }, async () => {
    await runGitManifestContract(largeBlobMergeContract, largeBlobMergeHandlers);
  });
});
