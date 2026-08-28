import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import {
  runGitManifestContract,
  type GitManifestHandlersFactory,
} from "./harness.js";
import { commitRootWorktreeFileOntoHeadViaFs, materializePlainSeed } from "./plain-seed.js";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "../dsl/manifest.js";
import { readLoose } from "../../../src/git/objectdb.js";
import { setMaxGitBuffer } from "../../../src/platform/proc.js";
import { mergeCommits } from "../../../src/merge/mergeCommits.js";

/** Name-only recursive walk of a loose tree (BOUNDARY assert; no git spawn). */
function listTreeNamesViaLoose(gitDir: string, treeOid: string, prefix = ""): string[] | null {
  const tree = readLoose(gitDir, treeOid.toLowerCase());
  if (!tree || tree.type !== "tree") {
    return null;
  }
  const names: string[] = [];
  let offset = 0;
  const body = tree.body;
  while (offset < body.length) {
    const sp = body.indexOf(0x20, offset);
    if (sp < 0) {
      return null;
    }
    const mode = body.toString("utf8", offset, sp);
    const nul = body.indexOf(0, sp + 1);
    if (nul < 0 || nul + 21 > body.length) {
      return null;
    }
    const name = body.toString("utf8", sp + 1, nul);
    const oid = body.subarray(nul + 1, nul + 21).toString("hex");
    offset = nul + 21;
    const rel = prefix ? `${prefix}/${name}` : name;
    if (mode === "40000" || mode === "040000") {
      const nested = listTreeNamesViaLoose(gitDir, oid, rel);
      if (!nested) {
        return null;
      }
      names.push(...nested);
    } else {
      names.push(rel);
    }
  }
  return names;
}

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
  /* SAFETY: asserted as ContractManifest. */ JSON.parse(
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

const largeBlobMergeHandlers: GitManifestHandlersFactory = (ctx, _commands) => {
  let base: string;
  let buf: Buffer;
  let ours: string;
  let result: Awaited<ReturnType<typeof mergeCommits>>;
  let merged: string[];

  return {
    "largeblob-harness-init": () => {
      materializePlainSeed(ctx.repoRoot);
    },
    "largeblob-config-user-name": () => {
      // seed
    },
    "largeblob-config-user-email": () => {
      // seed
    },
    "largeblob-seed-file": () => {
      // plain seed tip is the base; no extra seed.txt commit
    },
    "largeblob-git-add-seed": () => {
      // plain seed
    },
    "largeblob-git-commit-seed": () => {
      // plain seed
    },
    "largeblob-base-head": () => {
      base = fs.readFileSync(path.join(ctx.repoRoot, ".git", "refs", "heads", "main"), "utf8").trim();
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
      // FS commit below owns stage+commit.
    },
    "largeblob-git-commit-blob": () => {
      const sealed = commitRootWorktreeFileOntoHeadViaFs(ctx.repoRoot, "big.bin", "large blob");
      assert.equal(sealed.parent, base);
      ours = sealed.tip;
    },
    "largeblob-ours-head": () => {
      assert.ok(ours, "ours tip must come from the FS commit step");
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
      const names = listTreeNamesViaLoose(path.join(ctx.repoRoot, ".git"), result.tree);
      assert.ok(names, "merged tree must be loose for zero-git BOUNDARY assert");
      merged = names!;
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
