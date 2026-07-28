import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { runGitCard, type GitCardDefinition } from "./harness.js";
import { setMaxGitBuffer } from "../../../src/platform/proc.js";
import { readBlobsAtBatch } from "../../../src/git/plumbing.js";

// readBlobsAtBatch prefetches every HEAD blob for a changelist through one
// `git cat-file --batch`, so its stdout is the concatenation of all requested
// blob contents. On the synchronous git path that stdout is captured by a
// spawnSync buffer, so a large changelist of large files (a 1,692-file trace
// submit in the field) overflowed the cap and crashed the submit with
// `spawnSync git ENOBUFS`. The streaming async git path has no such cap. This
// contract pins that a single blob larger than the sync cap round trips through
// readBlobsAtBatch intact, which is only true off the capped path.
//
// The cap is lowered for the assertion rather than met with a 257MB blob. What
// the contract pins is the branch taken when content exceeds the CONFIGURED
// buffer, so a 2MiB blob against a 1MiB cap exercises exactly the same branch
// and still fails loudly if this ever regresses onto the sync path.
const SYNC_BUFFER_LIMIT_BYTES = 1024 * 1024;
const OVER_SYNC_BUFFER_BYTES = 2 * 1024 * 1024;
const LEAD_SENTINEL = 0x41;
const TAIL_SENTINEL = 0x5a;

const largeBlobBatchCard: GitCardDefinition = {
  name: "catfile-batch-large-blob",
  setup: (ctx) => {
    const buf = Buffer.alloc(OVER_SYNC_BUFFER_BYTES, 0x61);
    buf[0] = LEAD_SENTINEL;
    buf[buf.length - 1] = TAIL_SENTINEL;
    fs.writeFileSync(path.join(ctx.repoRoot, "big.bin"), buf);
    assert.equal(ctx.runCommand(["config", "--local", "user.name", "Contract Card"]).status, 0);
    assert.equal(ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]).status, 0);
  },
  commands: [
    { args: ["add", "big.bin"], expectStatus: 0 },
    { args: ["commit", "-m", "large blob"], expectStatus: 0 },
  ],
  sideEffects: [
    {
      name: "readBlobsAtBatch returns a blob larger than the sync git buffer intact",
      assert: async (ctx) => {
        const head = ctx.runCommand(["rev-parse", "HEAD"]).stdout.trim();
        setMaxGitBuffer(SYNC_BUFFER_LIMIT_BYTES);
        try {
          const blobs = await readBlobsAtBatch(head, ["big.bin"], ctx.repoRoot);
          const blob = blobs.get("big.bin");
          assert.ok(blob, "the large blob should be returned, not dropped");
          assert.equal(blob!.length, OVER_SYNC_BUFFER_BYTES, "the full blob content should stream through");
          assert.equal(blob![0], LEAD_SENTINEL, "the leading byte should survive the round trip");
          assert.equal(blob![blob!.length - 1], TAIL_SENTINEL, "the trailing byte should survive the round trip");
        } finally {
          setMaxGitBuffer();
        }
      },
    },
  ],
};

describe("git contract: cat-file --batch large blob", () => {
  it("streams a blob larger than the sync git buffer through readBlobsAtBatch", { concurrency: false }, async () => {
    await runGitCard(largeBlobBatchCard);
  });
});
