import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { runGitCard, type GitCardDefinition } from "./harness.js";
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

const largeBlobMergeCard: GitCardDefinition = {
  name: "merge-commits-large-blob",
  setup: (ctx) => {
    assert.equal(ctx.runCommand(["config", "--local", "user.name", "Contract Card"]).status, 0);
    assert.equal(ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]).status, 0);
    ctx.writeFile("seed.txt", "seed\n");
  },
  commands: [
    { args: ["add", "seed.txt"], expectStatus: 0 },
    { args: ["commit", "-m", "seed"], expectStatus: 0 },
  ],
  sideEffects: [
    {
      name: "mergeCommits merges a side whose changed blobs exceed the sync git buffer",
      assert: async (ctx) => {
        const base = ctx.runCommand(["rev-parse", "HEAD"]).stdout.trim();

        const buf = Buffer.alloc(OVER_SYNC_BUFFER_BYTES, 0x61);
        buf[0] = LEAD_SENTINEL;
        buf[buf.length - 1] = TAIL_SENTINEL;
        fs.writeFileSync(path.join(ctx.repoRoot, "big.bin"), buf);
        assert.equal(ctx.runCommand(["add", "big.bin"]).status, 0);
        assert.equal(ctx.runCommand(["commit", "-m", "large blob"]).status, 0);
        const ours = ctx.runCommand(["rev-parse", "HEAD"]).stdout.trim();

        const scratchIndex = path.join(ctx.repoRoot, ".merge-index");
        setMaxGitBuffer(SYNC_BUFFER_LIMIT_BYTES);
        let result;
        try {
          result = await mergeCommits(ctx.repoRoot, { base, ours, theirs: base }, scratchIndex);
        } finally {
          setMaxGitBuffer();
        }

        assert.equal(result.conflicts.length, 0, "an ours-only add is not a conflict");
        const merged = ctx.runCommand(["ls-tree", "-r", "--name-only", result.tree]).stdout.split("\n");
        assert.ok(merged.includes("big.bin"), "the large ours-only blob should survive into the merged tree");
      },
    },
  ],
};

describe("git contract: mergeCommits large blob", () => {
  it("merges a divergence whose blob reads exceed the sync git buffer", { concurrency: false }, async () => {
    await runGitCard(largeBlobMergeCard);
  });
});
