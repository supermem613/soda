// AUDIT KEEP_REAL_GIT: real cat-file --batch stream beyond sync maxBuffer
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

const largeBlobManifest = validateContractManifest(
  JSON.parse(
    fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/dsl/manifests/m04-basic-c.manifest.json"),
      "utf8",
    ),
  ) as ContractManifest,
);
const largeBlobContractCandidate = largeBlobManifest.contracts.find(
  (contract) => contract.id === "catfile-batch-large-blob",
);
if (!largeBlobContractCandidate) {
  throw new Error("manifest contract catfile-batch-large-blob is required");
}
const largeBlobContract: ContractManifestContract = largeBlobContractCandidate;

const largeBlobHandlers: GitManifestHandlersFactory = (ctx, commands) => {
  let head: string | undefined;
  let blob: Buffer | undefined;

  return {
    "catfile-large-harness-init": () => {
      const init = ctx.runCommand(["init"]);
      assert.equal(init.status, 0, "git init should succeed for contract cards");
    },
    "catfile-large-write-blob": () => {
      const buf = Buffer.alloc(OVER_SYNC_BUFFER_BYTES, 0x61);
      buf[0] = LEAD_SENTINEL;
      buf[buf.length - 1] = TAIL_SENTINEL;
      fs.writeFileSync(path.join(ctx.repoRoot, "big.bin"), buf);
    },
    "catfile-large-config-user-name": () => {
      const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
      assert.equal(userName.status, 0, "user.name should be configured");
    },
    "catfile-large-config-user-email": () => {
      const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
      assert.equal(userEmail.status, 0, "user.email should be configured");
    },
    "catfile-large-stage-blob": () => {
      const add = ctx.runCommand(["add", "big.bin"]);
      commands.push(add);
      assert.equal(add.status, 0, "catfile-batch-large-blob command add big.bin should exit 0");
    },
    "catfile-large-commit-blob": () => {
      const commit = ctx.runCommand(["commit", "-m", "large blob"]);
      commands.push(commit);
      assert.equal(commit.status, 0, "catfile-batch-large-blob command commit -m large blob should exit 0");
    },
    "catfile-large-resolve-head": () => {
      const result = ctx.runCommand(["rev-parse", "HEAD"]);
      assert.equal(result.status, 0, "HEAD should resolve");
      head = result.stdout.trim();
    },
    "catfile-large-read-batch": async () => {
      setMaxGitBuffer(SYNC_BUFFER_LIMIT_BYTES);
      try {
        const blobs = await readBlobsAtBatch(head!, ["big.bin"], ctx.repoRoot);
        blob = blobs.get("big.bin") ?? undefined;
      } catch (error) {
        setMaxGitBuffer();
        throw error;
      }
    },
    "catfile-large-output-assertions": () => {
      try {
        assert.ok(blob, "the large blob should be returned, not dropped");
        assert.equal(blob!.length, OVER_SYNC_BUFFER_BYTES, "the full blob content should stream through");
        assert.equal(blob![0], LEAD_SENTINEL, "the leading byte should survive the round trip");
        assert.equal(blob![blob!.length - 1], TAIL_SENTINEL, "the trailing byte should survive the round trip");
      } finally {
        setMaxGitBuffer();
      }
    },
  };
};

describe("git contract: cat-file --batch large blob", () => {
  it("streams a blob larger than the sync git buffer through readBlobsAtBatch", { concurrency: false }, async () => {
    await runGitManifestContract(largeBlobContract, largeBlobHandlers);
  });
});
